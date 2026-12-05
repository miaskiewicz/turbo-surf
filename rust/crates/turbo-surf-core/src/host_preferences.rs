//! Native preferences shared by request hints and page media queries.

/// The native macOS color preference, or the existing light request default on
/// platforms without a native preference reader. Guest scripts cannot change it.
pub fn color_scheme() -> &'static str {
    #[cfg(target_os = "macos")]
    return macos::capture();
    #[cfg(not(target_os = "macos"))]
    "light"
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{c_char, c_void};
    type Id = *mut c_void;
    #[link(name = "Foundation", kind = "framework")]
    extern "C" {}
    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Id;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> Id;
        fn objc_autoreleasePoolPop(pool: Id);
    }
    struct Pool(Id);
    impl Drop for Pool {
        fn drop(&mut self) {
            unsafe { objc_autoreleasePoolPop(self.0) }
        }
    }
    unsafe fn selector(name: &[u8]) -> Id {
        sel_registerName(name.as_ptr().cast())
    }
    unsafe fn object(receiver: Id, name: &[u8]) -> Id {
        let call: unsafe extern "C" fn(Id, Id) -> Id =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        call(receiver, selector(name))
    }
    unsafe fn string(value: &[u8]) -> Id {
        let call: unsafe extern "C" fn(Id, Id, *const c_char) -> Id =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        call(
            objc_getClass(c"NSString".as_ptr()),
            selector(b"stringWithUTF8String:\0"),
            value.as_ptr().cast(),
        )
    }
    unsafe fn read(defaults: Id) -> &'static str {
        let lookup: unsafe extern "C" fn(Id, Id, Id) -> Id =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let style = lookup(
            defaults,
            selector(b"objectForKey:\0"),
            string(b"AppleInterfaceStyle\0"),
        );
        let equal: unsafe extern "C" fn(Id, Id, Id) -> bool =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        // Objective-C messaging nil returns false: an absent style means light.
        if equal(style, selector(b"isEqual:\0"), string(b"Dark\0")) {
            "dark"
        } else {
            "light"
        }
    }
    pub(super) fn capture() -> &'static str {
        unsafe {
            let _pool = Pool(objc_autoreleasePoolPush());
            read(object(
                objc_getClass(c"NSUserDefaults".as_ptr()),
                b"standardUserDefaults\0",
            ))
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn native_preference_reads_dark_light_and_absent_without_changing_host() {
            unsafe {
                let _pool = Pool(objc_autoreleasePoolPush());
                let class = objc_getClass(c"NSDictionary".as_ptr());
                let make: unsafe extern "C" fn(Id, Id, Id, Id) -> Id =
                    std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                for (value, expected) in [
                    (string(b"Dark\0"), "dark"),
                    (string(b"Light\0"), "light"),
                    (
                        object(objc_getClass(c"NSNull".as_ptr()), b"null\0"),
                        "light",
                    ),
                ] {
                    let defaults = make(
                        class,
                        selector(b"dictionaryWithObject:forKey:\0"),
                        value,
                        string(b"AppleInterfaceStyle\0"),
                    );
                    assert_eq!(read(defaults), expected);
                }
                assert_eq!(read(object(class, b"dictionary\0")), "light");
                assert_eq!(super::super::color_scheme(), capture());
            }
        }
    }
}
