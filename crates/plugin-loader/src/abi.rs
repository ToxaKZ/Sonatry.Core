use std::ffi::{c_char, c_void};

pub(crate) type Create = unsafe extern "C" fn(*const c_char, *mut c_char, usize) -> *mut c_void;
pub(crate) type Destroy = unsafe extern "C" fn(*mut c_void);
pub(crate) type Process = unsafe extern "C" fn(
    *mut c_void,
    u64,
    u32,
    u16,
    *const f32,
    usize,
    *mut f32,
    usize,
    *mut usize,
    *mut c_char,
    usize,
) -> i32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct AudioPluginV1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub descriptor_json: *const c_char,
    pub descriptor_json_length: usize,
    pub create: Option<Create>,
    pub destroy: Option<Destroy>,
    pub process: Option<Process>,
}
