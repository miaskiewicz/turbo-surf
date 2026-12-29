//! Bounded diagnostic source transport through normal native fetch policies.
use super::*;
use crate::diagnostic_budget::{SourceKind, SourceTicket, MAX_SOURCE_BYTES};
use crate::runtime::diagnostic::ScriptRequest;

pub(super) async fn fetch(
    url: &str,
    mut context: RequestContext,
    mut headers: BTreeMap<String, String>,
    hints: &ClientHints,
    jar: &mut CookieJar,
    policies: ScriptPolicies<'_>,
    selected: (&str, ScriptRequest),
) -> Result<ScriptResponse, String> {
    let (integrity, owner) = selected;
    owner.seed.check_source_identity(url)?;
    owner.seed.check_source_identity(&owner.identity)?;
    // Native mixed-content/CSP admission precedes source admission and all I/O.
    admit(&context, &policies, url, false)?;
    let ticket = owner.seed.budget().admit(owner.kind, &owner.identity)?;
    let initial = owner.seed.requests().initial_headers(&headers)?;
    headers = initial.clone();
    let result = drive(
        url,
        Driver {
            context: &mut context,
            headers: &mut headers,
            initial: &initial,
            hints,
            jar,
            policies: &policies,
            integrity,
            owner: &owner,
            ticket: &ticket,
        },
    )
    .await;
    if let Err(error) = &result {
        owner.seed.note_error(error);
    }
    result
}
struct Driver<'a, 'p> {
    context: &'a mut RequestContext,
    headers: &'a mut BTreeMap<String, String>,
    initial: &'a BTreeMap<String, String>,
    hints: &'a ClientHints,
    jar: &'a mut CookieJar,
    policies: &'a ScriptPolicies<'p>,
    integrity: &'a str,
    owner: &'a ScriptRequest,
    ticket: &'a SourceTicket,
}
struct Hop<'a, 'p> {
    target: &'a str,
    context: &'a RequestContext,
    headers: &'a BTreeMap<String, String>,
    hints: &'a ClientHints,
    jar: &'a mut CookieJar,
    policies: &'a ScriptPolicies<'p>,
    owner: &'a ScriptRequest,
    max: usize,
}
async fn drive(url: &str, driver: Driver<'_, '_>) -> Result<ScriptResponse, String> {
    let Driver {
        context,
        headers,
        initial,
        hints,
        jar,
        policies,
        integrity,
        owner,
        ticket,
    } = driver;
    let mut target = url.to_owned();
    let mut redirected = false;
    for hop in 0..=20 {
        owner.seed.budget().check()?;
        owner.seed.check_source_identity(&target)?;
        let parsed = admit(context, policies, &target, redirected)?;
        if !redirected && matches!(parsed.scheme(), "data" | "blob") {
            let response = local_response(parsed, policies, owner)?;
            return finish_source(
                response, context, false, redirected, integrity, owner, ticket,
            );
        }
        let cross_origin = network_admit(&parsed, context, &target)?;
        owner.seed.requests().hop_headers(
            &target,
            initial,
            headers,
            crate::runtime::cookie_now(),
        )?;
        let mut permit = owner.seed.budget().network_permit().await?;
        let response = tokio::select! {
            biased;
            _=owner.seed.budget().cancelled()=>return Err(owner.seed.budget().check().unwrap_err()),
            response=network_hop(Hop {target:&target,context,headers,hints,jar,policies,owner,max:permit.max_bytes()})=>match response {
                Ok(response)=>response,
                Err(error)=>return Err(owner.seed.budget().fail(&error)),
            },
        };
        permit.complete(response.body_bytes.len())?;
        let Some(location) = redirect_location(&response) else {
            let result = finish_source(
                response,
                context,
                cross_origin,
                redirected,
                integrity,
                owner,
                ticket,
            );
            drop(permit);
            return result;
        };
        drop(permit);
        let next = redirect_target(&parsed, &location, owner, hop)?;
        apply_redirect(context, headers, &target, &next, &response.headers);
        target = next;
        redirected = true;
    }
    unreachable!("bounded script redirect loop")
}
fn redirect_target(
    parsed: &url::Url,
    location: &str,
    owner: &ScriptRequest,
    hop: usize,
) -> Result<String, String> {
    if hop == 20 {
        return Err("Script redirect limit exceeded".into());
    }
    owner.seed.check_source_identity(location)?;
    let next = parsed.join(location).map_err(|error| error.to_string())?;
    owner.seed.check_source_identity(next.as_str())?;
    Ok(next.to_string())
}
fn apply_redirect(
    context: &mut RequestContext,
    headers: &mut BTreeMap<String, String>,
    target: &str,
    next: &str,
    response_headers: &[(String, String)],
) {
    if !same_origin(target, next) {
        headers.retain(|name, _| !name.eq_ignore_ascii_case("authorization"));
    }
    context.apply_referrer_policy_headers(response_headers);
    context.follow_redirect(target, next);
}

async fn network_hop(hop: Hop<'_, '_>) -> Result<FetchResult, String> {
    let Hop {
        target,
        context,
        headers,
        hints,
        jar,
        policies,
        owner,
        max,
    } = hop;
    let embedder = policies.embedder;
    let response_policy = |context: &RequestContext, target: &str, headers: &[(String, String)]| {
        crate::resource_policy::embedder_allowed(embedder, context, target, headers)
            && (context.mode != RequestMode::Cors
                || !(context.opaque_origin
                    || context.origin_tainted
                    || !same_origin(context.source.as_deref().unwrap_or(""), target))
                || crate::fetch_cors::allowed(context, headers))
    };
    let profile = owner.seed.requests().profile_for(target);
    let mut response = turbo_surf_core::net::fetch_stream(
        target,
        FetchOptions {
            now: crate::runtime::cookie_now(),
            profile: Some(&profile),
            http_credentials: policies.http_credentials,
            max_bytes: Some(policies.max_bytes.unwrap_or(max).min(max)),
            http_cache: policies.http_cache,
            response_policy: Some(&response_policy),
            response_side_effects: policies.response_side_effects,
            response_observer: policies.response_observer,
            cache_partition: policies.cache_partition.into(),
            headers: headers.clone(),
            context: Some(context.clone()),
            client_hints: Some(hints),
            jar: Some(jar),
            allow_non_html: true,
            max_redirects: Some(0),
            ..Default::default()
        },
    )
    .await
    .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .body
        .next_chunk()
        .await
        .map_err(|error| error.to_string())?
    {
        if chunk.len() > max.saturating_sub(bytes.len()) {
            return Err(owner
                .seed
                .budget()
                .fail("Diagnostic network source exceeds remaining byte budget"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(FetchResult {
        html: String::new(),
        body_bytes: bytes,
        headers: response.headers,
        final_url: response.final_url,
        status: response.status,
        status_text: response.status_text,
        redirected: response.redirected,
        content_type: response.content_type,
    })
}
fn remaining(owner: &ScriptRequest) -> Result<usize, String> {
    Ok(MAX_SOURCE_BYTES.saturating_sub(owner.seed.budget().snapshot()?.decoded_source_bytes))
}
fn local_response(
    mut url: url::Url,
    policies: &ScriptPolicies<'_>,
    owner: &ScriptRequest,
) -> Result<FetchResult, String> {
    url.set_fragment(None);
    let max = remaining(owner)?;
    let (bytes, mime) = if url.scheme() == "blob" {
        let (bytes, mime) = policies
            .blob
            .and_then(|lookup| lookup(url.as_str()))
            .ok_or("Script blob: URL is not in the store")?;
        if bytes.len() > max {
            return Err(owner
                .seed
                .budget()
                .fail("Diagnostic blob source exceeds remaining byte budget"));
        }
        (bytes.to_vec(), mime)
    } else {
        bounded_data(url.as_str(), max).map_err(|error| owner.seed.budget().fail(&error))?
    };
    Ok(FetchResult {
        html: String::new(),
        body_bytes: bytes,
        headers: vec![("content-type".into(), mime.clone())],
        final_url: url.into(),
        status: 200,
        status_text: "OK".into(),
        redirected: false,
        content_type: mime,
    })
}
fn bounded_data(url: &str, max: usize) -> Result<(Vec<u8>, String), String> {
    let (meta, payload) = url
        .strip_prefix("data:")
        .and_then(|body| body.split_once(','))
        .ok_or("Script data: URL is not valid")?;
    let (meta, base64) = meta
        .trim()
        .rsplit_once(';')
        .filter(|(_, last)| last.trim().eq_ignore_ascii_case("base64"))
        .map_or((meta.trim(), false), |(mime, _)| (mime.trim(), true));
    let mime = if meta.is_empty() || meta.starts_with(';') {
        format!("text/plain;charset=US-ASCII{meta}")
    } else {
        meta.into()
    };
    let limit = if base64 {
        max.div_ceil(3).saturating_mul(4).saturating_add(2)
    } else {
        max
    };
    let mut bytes = Vec::new();
    for byte in percent_encoding::percent_decode_str(payload) {
        if base64 && byte.is_ascii_whitespace() {
            continue;
        }
        if bytes.len() == limit {
            return Err("Diagnostic data source exceeds remaining byte budget".into());
        }
        bytes.push(byte);
    }
    if base64 {
        use base64::Engine;
        let config = base64::engine::general_purpose::GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent);
        let engine = base64::engine::general_purpose::GeneralPurpose::new(
            &base64::alphabet::STANDARD,
            config,
        );
        let mut output = vec![0; max];
        let length = engine
            .decode_slice(&bytes, &mut output)
            .map_err(|_| "Script data: URL is invalid or exceeds remaining byte budget")?;
        output.truncate(length);
        bytes = output;
    }
    Ok((bytes, mime))
}
fn decode_bounded(bytes: &[u8], mime: &str, max: usize) -> Result<String, String> {
    let encoding = mime
        .split(';')
        .skip(1)
        .filter_map(|part| part.split_once('='))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("charset"))
        .and_then(|(_, label)| encoding_rs::Encoding::for_label(label.trim().as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let encoding = encoding_rs::Encoding::for_bom(bytes).map_or(encoding, |(encoding, _)| encoding);
    let mut decoder = encoding.new_decoder_with_bom_removal();
    let mut text = String::new();
    let mut scratch = [0_u8; 4096];
    let mut offset = 0;
    loop {
        let (result, read, written, _) =
            decoder.decode_to_utf8(&bytes[offset..], &mut scratch, true);
        if written > max.saturating_sub(text.len()) {
            return Err("Diagnostic decoded source exceeds remaining byte budget".into());
        }
        let chunk = std::str::from_utf8(&scratch[..written])
            .map_err(|_| "Diagnostic decoder returned invalid UTF-8")?;
        text.try_reserve_exact(written)
            .map_err(|_| "Diagnostic decoded source allocation failed")?;
        text.push_str(chunk);
        offset += read;
        if result == encoding_rs::CoderResult::InputEmpty {
            return Ok(text);
        }
        if read == 0 && written == 0 {
            return Err("Diagnostic source decoder made no progress".into());
        }
    }
}
fn finish_source(
    response: FetchResult,
    context: &RequestContext,
    cross: bool,
    redirected: bool,
    integrity: &str,
    owner: &ScriptRequest,
    ticket: &SourceTicket,
) -> Result<ScriptResponse, String> {
    let mut result = finish(response, context, cross, redirected, integrity)?;
    if !(200..300).contains(&result.response.status) {
        owner
            .seed
            .note_error(&format!("Script HTTP status {}", result.response.status));
    }
    result.response.html = decode_bounded(
        &result.response.body_bytes,
        &result.response.content_type,
        remaining(owner)?,
    )
    .map_err(|error| owner.seed.budget().fail(&error))?;
    ticket.charge_decoded(result.response.html.len())?;
    if owner.kind == SourceKind::Classic {
        owner.seed.remember_classic(
            &result.response.final_url,
            &result.response.html,
            ticket.clone(),
        )?;
    }
    owner.seed.budget().check()?;
    Ok(result)
}

#[cfg(test)]
#[path = "script_fetch_diagnostic_tests.rs"]
mod tests;
