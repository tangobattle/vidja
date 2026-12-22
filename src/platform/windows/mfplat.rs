//! Media Foundation's functions, found as a video is first made. Linked, a program would not start at all on a Windows
//! without them (the N editions, until their Media Feature Pack is installed): here only its videos aren't made.

#![allow(non_snake_case)]

use std::ffi::c_void;
use std::sync::OnceLock;
use windows::Win32::Media::MediaFoundation::{IMFActivate, IMFMediaBuffer, IMFMediaType, IMFSample, MFT_ENUM_FLAG, MFT_REGISTER_TYPE_INFO};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{Error, GUID, HRESULT, Interface, PCSTR, Result, Type, s, w};

/// `mfplat.dll`'s function `name`, or why there is none.
fn find(name: PCSTR) -> Result<unsafe extern "system" fn() -> isize> {
    static LIBRARY: OnceLock<Result<usize>> = OnceLock::new();
    // SAFETY: a system library, from the system's folder alone, and never let go.
    let library = LIBRARY.get_or_init(|| unsafe { LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.map(|l| l.0 as usize)).clone()?;
    // SAFETY: the library stays loaded, and `name` ends in a nul.
    unsafe { GetProcAddress(windows::Win32::Foundation::HMODULE(library as *mut c_void), name) }.ok_or_else(Error::from_thread)
}

/// `find` as a function of the type `$f`.
macro_rules! function {
    ($name:literal, $f:ty) => {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, $f>(find(s!($name))?)
    };
}

/// What `make` puts where it is told to.
unsafe fn made<T: Interface>(make: impl FnOnce(*mut *mut c_void) -> HRESULT) -> Result<T> {
    let mut to = std::ptr::null_mut();
    // SAFETY: a function that succeeds puts a `T` there.
    unsafe { make(&mut to).and_then(|| Type::from_abi(to)) }
}

// SAFETY, of each: its signature is mfapi.h's.

pub(super) unsafe fn MFStartup(version: u32, flags: u32) -> Result<()> {
    unsafe { function!("MFStartup", unsafe extern "system" fn(u32, u32) -> HRESULT)(version, flags).ok() }
}

pub(super) unsafe fn MFShutdown() -> Result<()> {
    unsafe { function!("MFShutdown", unsafe extern "system" fn() -> HRESULT)().ok() }
}

pub(super) unsafe fn MFCreateMediaType() -> Result<IMFMediaType> {
    unsafe {
        let create = function!("MFCreateMediaType", unsafe extern "system" fn(*mut *mut c_void) -> HRESULT);
        made(|to| create(to))
    }
}

pub(super) unsafe fn MFCreateSample() -> Result<IMFSample> {
    unsafe {
        let create = function!("MFCreateSample", unsafe extern "system" fn(*mut *mut c_void) -> HRESULT);
        made(|to| create(to))
    }
}

pub(super) unsafe fn MFCreateMemoryBuffer(length: u32) -> Result<IMFMediaBuffer> {
    unsafe {
        let create = function!("MFCreateMemoryBuffer", unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT);
        made(|to| create(length, to))
    }
}

pub(super) unsafe fn MFTEnumEx(
    category: GUID,
    flags: MFT_ENUM_FLAG,
    input: Option<*const MFT_REGISTER_TYPE_INFO>,
    output: Option<*const MFT_REGISTER_TYPE_INFO>,
    activates: *mut *mut Option<IMFActivate>,
    count: *mut u32,
) -> Result<()> {
    type Enum = unsafe extern "system" fn(
        GUID,
        u32,
        *const MFT_REGISTER_TYPE_INFO,
        *const MFT_REGISTER_TYPE_INFO,
        *mut *mut Option<IMFActivate>,
        *mut u32,
    ) -> HRESULT;
    let of = |given: Option<*const MFT_REGISTER_TYPE_INFO>| given.unwrap_or(std::ptr::null());
    unsafe { function!("MFTEnumEx", Enum)(category, flags.0 as u32, of(input), of(output), activates, count).ok() }
}
