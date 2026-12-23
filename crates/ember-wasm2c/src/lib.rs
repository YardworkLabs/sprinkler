mod memory;
#[doc(hidden)]
pub mod rt;
#[doc(hidden)]
pub mod wasi;

#[doc(hidden)]
pub use ember_abi as abi;
#[doc(hidden)]
pub use ember_script::HOST_API;
pub use memory::{Memory, Scalar};

include!("imports.g.rs");

#[macro_export]
macro_rules! link {
    () => {
        #[allow(
            unused_imports,
            unused_variables,
            clippy::too_many_arguments,
            clippy::unnecessary_cast
        )]
        mod ember_wasm2c_link {
            use $crate::abi::*;
            use $crate::rt::*;
            use $crate::{HOST_API, Memory};

            #[unsafe(export_name = "w2c_ember0x2Dhost_registerScratch")]
            extern "C" fn register_scratch_import(
                _: *mut ::core::ffi::c_void,
                addr: u32,
                len: i32,
            ) {
                register_scratch(addr, len);
            }

            #[unsafe(export_name = "w2c_ember0x2Dhost_moduleMask")]
            extern "C" fn module_mask_import(_: *mut ::core::ffi::c_void) -> i32 {
                module_mask()
            }

            #[unsafe(export_name = "w2c_ember0x2Dhost_moduleMaskHigh")]
            extern "C" fn module_mask_high_import(_: *mut ::core::ffi::c_void) -> i32 {
                module_mask_high()
            }

            #[unsafe(export_name = "w2c_ember0x2Dhost_moduleVersion")]
            extern "C" fn module_version_import(_: *mut ::core::ffi::c_void, slot: i32) -> i32 {
                module_version(slot)
            }

            #[unsafe(export_name = "twine_wasm2c_trap")]
            extern "C" fn trap_import(message: *const ::core::ffi::c_char) {
                // SAFETY: the glue passes a NUL-terminated message.
                unsafe { trapped(message) }
            }

            $crate::wasi!();
            $crate::imports!();
        }
    };
}
