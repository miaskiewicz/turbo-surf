# Bounded accessibility audit

> WIP for #624. Preserved for later work; not validated or released.


`a11y_audit` returns structured findings over the existing Surf role/name and
DOM accessibility model. It is an initial diagnostic rule profile, not an
axe-core runner, a full browser accessibility tree, or a WCAG conformance
certificate. A zero-finding report does not mean the page is accessible.

## Supported profile

The `surf-dom-audit-v1` profile checks these conditions:

| Rule ID | Condition reported | Related criterion |
| --- | --- | --- |
| `button-name` | A button role has no name in Surf's model; native submit/reset defaults apply only when no explicit naming source overrides them. Image-submit inputs use their alt/title source (or value when alt is absent); button placeholder attributes and a button element's value do not name it. | WCAG 4.1.2 |
| `link-name` | A link has no name; an anchor without `href` is not treated as a link. | WCAG 2.4.4 |
| `image-alt` | An image lacks an alternative or explicit decorative role. Empty `alt` is accepted; a resolved empty ARIA naming source still overrides fallback alt/title. Multi-token roles are unmeasured. | WCAG 1.1.1 |
| `label` | An input/select/textarea lacks a nonempty associated label, ARIA naming source or title. A placeholder or current value alone is not a label. | WCAG 4.1.2 |
| `frame-title` | An iframe lacks a nonempty `title`. | WCAG 4.1.2 |
| `aria-checked` | An explicit single checkbox/radio/switch role lacks a valid checked state. Native checkbox/radio state is respected; only checkbox admits `mixed`. | WCAG 4.1.2 |
| `landmark-one-main` | More than one exposed main landmark occurs in the audited scope. | Best practice |
| `landmark-unique` | Supported landmarks share the same role and accessible name. Native navigation and explicit main/navigation/complementary/banner/contentinfo/search/region roles are included. | Best practice |
| `document-title` | The document lacks a nonempty HTML title directly inside its head. SVG/body titles do not satisfy this rule. Whole-document audits only. | WCAG 2.4.2 |
| `html-has-lang` | The HTML document has no nonempty language declaration. Whole-document audits only; language-tag validity is not checked. | WCAG 3.1.1 |

Findings include `ruleId`, `impact`, `help`, the related `wcag` criterion or
`best-practice`, and affected `nodes`. Each node contains a diagnostic CSS
selector, tag, role and name. These are capture-local diagnostics, not durable
native element identities. `ref` is explicitly null. Names are limited to 256
Unicode scalars, tags and roles to 128; truncation flags retain that distinction.
A path deeper than the selector helper's bound is unavailable rather than a
fabricated selector. The admitted document depth normally prevents that case.

## Scope and live state

Without `selector`, the tool audits the current document. With `selector`, it
audits every matching subtree, including each matching root, and emits each
node/rule pair once even when selected subtrees overlap. Associated labels may
be outside the selected subtree. Shared `aria::explicit_accessible_name` supplies
ordered ID references, ARIA labels and native labels. It preserves an explicitly
resolved empty name. A wrapping label names only its first labelable descendant;
a label's own ARIA name is reused. Placeholder/value fallbacks are excluded from
the form-label criterion. The audit has no second label-association engine. A missing match gives an empty scoped audit;
a malformed checked selector is an error. Document title/language rules are
not listed as evaluated for a subtree audit.

Static sessions use the current parsed Tree. Retained sessions obtain one
trusted live document snapshot and retain its target/frame/document-generation
provenance in `scope`; guest replacements of public DOM methods cannot replace
that serialization. `target`, `frame`, `session_name`, `document_generation` and
`timeout_ms` use the existing retained resolver. Foreign/stale targets and
retired frames reject. Child documents are audited only when addressed explicitly;
the main document does not silently claim to audit iframe contents. The read
does not overwrite the selected Page's static projection or emit action refs.

Visibility uses Surf's declared-CSS accessibility predicate: hidden and
aria-hidden ancestors, display:none and hidden/collapse visibility are excluded.
Opacity alone does not remove a node from this audit. This uses serialized
DOM/style rules, including in retained mode; private CSSOM changes, external
stylesheets, active media preferences and compositor state are not reconstituted.
The report states that model. `unmeasuredRoleFallbackNodes` counts scanned nodes
whose role-token fallback is outside this profile; no image-alt critical finding
is manufactured by guessing the effective role for those images.
Localized image-submit default names are not synthesized by this diagnostic model.
Complete browser accessible-name computation,
role-token fallback, all required ARIA attributes/relationships, keyboard and
screen-reader behavior, shadow trees and contrast are outside this first profile.
`notEvaluated` always records those limits. No contrast pass is inferred from
absent or unsupported color/compositing data.

## Bounds and result completeness

An admitted document is at most 2 MiB of serialized HTML, 20,000 DOM nodes and
128 element levels. Oversize/deep documents reject before recursive semantic
work. Defaults are `max_nodes:10000`, `max_findings:100`, `max_bytes:32768`;
accepted ranges are 1–20,000 nodes, 1–200 findings, and 2,048–65,536 bytes.

`scanComplete` says whether the selected nodes were all scanned. `totalFindings`
is the count observed within that scan, plus whole-document title/language rules
when applicable. `truncated` says some observed findings were omitted by the
finding or byte cap; no omitted finding is called a pass. Output is bounded
by the exact serialized JSON byte length. Source caps bound the Rust rule pass;
the retained `timeout_ms` applies to the native snapshot phase. Cancellation
while that snapshot is pending uses the existing actor cancellation mechanism.
