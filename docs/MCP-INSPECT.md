# Live element geometry and computed styles

> WIP for #616. Preserved for later work; not validated or released.


Open a retained Page with `create_page`, then call `get_box` or `get_styles`.
Both accept one CSS `selector` or one scoped semantic-snapshot `ref`.
`target`, `frame`, `document_generation`, `session_name` and `timeout_ms` use
the existing retained document ownership and deadline rules. Static sessions
reject these live reads. An absent selector match returns null. A stale ref,
invalid selector, unavailable layout, foreign target or retired frame rejects.

`get_box` returns `x`, `y`, `width`, `height`, `top`, `right`, `bottom` and `left`
in viewport CSS pixels. Hidden elements retain native zero-box behavior.
Dimensions follow the native DOM rectangle; computed CSS width may describe
its content box and differ from the border-box rectangle.

`get_styles` accepts an optional `properties` array of CSS property names,
including custom properties. It returns resolved `getPropertyValue` strings.
Unknown properties return an empty string. An empty array returns an empty
object for an existing element. Omission enumerates the native computed
CSS declaration. That declaration is sparse: lazily computed default properties
may be absent from enumeration. Request such properties explicitly when needed.

At most 128 requested names, 256 UTF-8 bytes per name, 1024 enumerated properties
and 65536 UTF-16 code units of combined keys/values are accepted. Excess rejects;
there is no silently truncated successful result. Native methods, declaration
getters and rectangle getters are captured before page scripts, so replacing
public methods or polluting locator prototypes cannot redirect a trusted read.
