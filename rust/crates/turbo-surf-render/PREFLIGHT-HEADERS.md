# Preflight response headers

CORS admits or rejects the actual request from the OPTIONS response status and
headers. Its response body is irrelevant. Waiting for that body can stall a valid
PUT even though Chrome has already completed it.

`fetch_cors::authorize_streaming_request` uses the existing streaming transport to
obtain metadata and applies the same status, origin, method, and header checks.
Dropping the unused response body releases its transport ownership; no detached
reader or synthetic stream lifetime is added. Redirect and host-network policy
still use the core manual-hop path.

The localhost Chrome 156.0.8078.80 control holds a four-byte OPTIONS response body
after flushing valid headers. Chrome sends PUT and receives `done` before that
body is released. The fixture pins the recorder and executable hashes. Native
regressions cover that behavior plus rejection from a bad status or disallowed
method while the body remains held.

Reproduce the browser control with:

```sh
node harness/detection/preflight-body-chrome.mjs "$CHROME" /tmp/preflight.json
```

This fixes preflight admission. It does not claim that every stream dependency in
the full identity battery matches Chrome; that remains a separate wire check.
