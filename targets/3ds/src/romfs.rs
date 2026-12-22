use std::{
    ffi::{CStr, c_char},
    path::{Component, Path},
    ptr,
};

#[cfg(feature = "seek-lz4")]
type Handle = ember_pack::blocks::Asset;
#[cfg(not(feature = "seek-lz4"))]
type Handle = std::fs::File;

// SAFETY: the caller must pass a NUL-terminated `name` and a `length` that is writable.
#[unsafe(no_mangle)]
unsafe extern "C" fn e3ds_asset_open(name: *const c_char, length: *mut i64) -> *mut Handle {
    let open = || {
        // SAFETY: the caller keeps `name` alive and NUL-terminated for this call.
        let name = unsafe { CStr::from_ptr(name) }.to_str().ok()?;
        if name.is_empty()
            || name.contains([':', '\\'])
            || Path::new(name)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return None;
        }
        let path = Path::new(crate::ASSET_ROOT).join(name);
        #[cfg(feature = "seek-lz4")]
        let file = Handle::with_decoder(
            std::fs::File::open(&path).ok()?,
            ember_pack::blocks::MAGIC,
            crate::lz4::decode,
        )
        .ok()?;
        #[cfg(not(feature = "seek-lz4"))]
        let file = Handle::open(&path).ok()?;
        #[cfg(feature = "seek-lz4")]
        let size = file.len();
        #[cfg(not(feature = "seek-lz4"))]
        let size = file.metadata().ok()?.len();
        // SAFETY: length is an out parameter valid until this function returns.
        unsafe { *length = i64::try_from(size).ok()? };
        Some(Box::into_raw(Box::new(file)))
    };
    open().unwrap_or(ptr::null_mut())
}

// SAFETY: the caller must pass an open handle that no other thread uses during the call, and `count` writable bytes at `dst`.
#[unsafe(no_mangle)]
unsafe extern "C" fn e3ds_asset_read_at(
    handle: *mut Handle,
    offset: i64,
    dst: *mut u8,
    count: usize,
) -> isize {
    if offset < 0 || count > isize::MAX as usize {
        return -1;
    }
    if count == 0 {
        return 0;
    }
    // SAFETY: the caller has exclusive use of the handle, and `dst` holds `count` writable bytes.
    let (file, buf) = unsafe { (&mut *handle, std::slice::from_raw_parts_mut(dst, count)) };
    #[cfg(feature = "seek-lz4")]
    let result = file.read_at(offset as u64, buf);
    #[cfg(not(feature = "seek-lz4"))]
    let result = {
        use std::io::{Read, Seek, SeekFrom};
        file.seek(SeekFrom::Start(offset as u64))
            .and_then(|_| file.read(buf))
    };
    result.map_or(-1, |n| n as isize)
}

// SAFETY: the caller must pass a handle from `e3ds_asset_open` once, and not use it afterwards.
#[unsafe(no_mangle)]
unsafe extern "C" fn e3ds_asset_close(handle: *mut Handle) {
    // SAFETY: the caller hands back the pointer from open exactly once.
    unsafe { drop(Box::from_raw(handle)) };
}
