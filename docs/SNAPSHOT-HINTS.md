# Snapshot control hints

> WIP for #619. Preserved for later work; not validated or released.


Semantic `snapshot` views add optional `hint` metadata when a returned control
has an empty accessible name, or its name equals another returned control's
name. A unique nonempty name keeps the existing output without a hint.
Controls without useful signals also omit `hint`.

For example, an unnamed cart button can return:

```json
{"role":"button","name":"","hint":"icon:cart; data-testid:add-to-cart; in:Blue shirt","ref":"snapshot-…:e1"}
```

The hint does not become the accessible name. Role/name matching stays on the
same name, and actions use the same scoped ref and native identity. A hint-only
change does not invalidate a ref. Snapshot diffs may report changed metadata.

The hint joins available parts with `; `, in this order:

- `icon:` uses a control's nonblank `data-icon`, a descendant's `data-icon`,
  the first descendant SVG `use` fragment (`href`, then `xlink:href`), or the
  first icon class. Class prefixes are `fa-`, `bi-`, `icon-`, `lucide-`, `ti-`
  and `mdi-`; Font Awesome style-only classes are skipped, including fixed width,
  spin/pulse, sizing (`fa-xs` through named sizes and `fa-1x`–`fa-10x`),
  rotation/flip and pull/border utilities. A utility before `fa-heart` does not
  hide the actual glyph class.
- `img:` uses the first descendant image's authored `src`, or the control's own
  `src` for an image/image input. It returns a decoded filename without the
  URL's origin, query or fragment. `data:`, `blob:` and other non-file schemes
  provide no filename.
- `data-testid:`, `name:` or `id:` uses the first stable value. The conservative
  generated-ID check skips numeric-only values, long hexadecimal/UUID values,
  values over 128 UTF-8 bytes and common React/Radix/Headless UI/MUI/Ember/CSS
  generator prefixes. It is a documented heuristic, not a claim to recognize
  every framework's ID generator.
- `in:` uses normalized raw text from the nearest containing table row, list
  item or article. It is contextual author text, not an accessible-name result
  or a visibility claim.

Static hints read the selected parsed node. Retained hints collect private,
source-bound signals from the actual native node paired with its retained
identity, in the addressed document. They do not join serialized element
positions to native handles. A child frame's hints stay in that child realm.
The collector captures DOM intrinsics before page scripts, so replacing public
query/attribute/text APIs does not supply forged hint signals.

Signals are read only for potentially ambiguous controls. The final output
checks ambiguity after view/count/byte trimming, so only collisions among
returned refs keep named-control hints. Each capture caches a container's text
once; a later capture reads it again. Each raw signal is at most 512 Unicode
characters; icon-class discovery examines the first 16 descendants with a class.
Each displayed part is at most 96 characters, and the complete hint is at most
512 UTF-8 bytes. The existing snapshot byte/control budgets still apply.
Malformed guest UTF-16 metadata is made well formed before its JSON handoff.
These are best-effort hints; missing signals do not invent a label or identity.
