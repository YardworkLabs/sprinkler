use std::ffi::c_void;
use std::sync::Mutex;

ember_wasm2c::link!();

const MEMORY_LEN: usize = 4096;

static MEMORY: Mutex<[u8; MEMORY_LEN]> = Mutex::new([0; MEMORY_LEN]);
static OUT: Mutex<Vec<f64>> = Mutex::new(Vec::new());
static SERIAL: Mutex<()> = Mutex::new(());

#[unsafe(no_mangle)]
unsafe extern "C" fn twine_wasm2c_memory(end: *mut *mut u8, size: *mut u64) {
    let mut memory = MEMORY.lock().unwrap();
    // SAFETY: the runtime passes two writable out pointers; the buffer is a static that lives for the program.
    unsafe {
        *end = memory.as_mut_ptr().add(MEMORY_LEN);
        *size = MEMORY_LEN as u64;
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn twine_wasm2c_out(leaves: u32, values: *const f64) {
    // SAFETY: the runtime passes `leaves` readable values.
    let values = unsafe { std::slice::from_raw_parts(values, leaves as usize) };
    OUT.lock().unwrap().extend_from_slice(values);
}

unsafe extern "C" {
    #[link_name = "w2c_ember0x2Dhost_moduleMask"]
    fn module_mask_import(instance: *mut c_void) -> i32;
    #[link_name = "w2c_ember0x2Dhost_moduleMaskHigh"]
    fn module_mask_high_import(instance: *mut c_void) -> i32;
    #[link_name = "w2c_ember0x2Dhost_moduleVersion"]
    fn module_version_import(instance: *mut c_void, slot: i32) -> i32;
    #[link_name = "w2c_ember0x2Dhost_registerScratch"]
    fn register_scratch_import(instance: *mut c_void, addr: u32, len: i32);
    #[link_name = "w2c_ember_ember_web_scratch_get"]
    fn scratch_get_import(instance: *mut c_void, index: u32) -> f64;
    #[link_name = "w2c_wasi__snapshot__preview1_random_get"]
    fn random_get_import(instance: *mut c_void, buf: u32, len: u32) -> u32;
    #[link_name = "w2c_wasi__snapshot__preview1_clock_time_get"]
    fn clock_time_get_import(instance: *mut c_void, id: u32, precision: u64, out: u32) -> u32;
    #[link_name = "w2c_wasi__snapshot__preview1_fd_write"]
    fn fd_write_import(instance: *mut c_void, fd: u32, iovs: u32, n: u32, nwritten: u32) -> u32;
    #[link_name = "w2c_wasi__snapshot__preview1_fd_close"]
    fn fd_close_import(instance: *mut c_void, fd: u32) -> u32;
}

fn write_wasm(addr: usize, bytes: &[u8]) {
    let mut memory = MEMORY.lock().unwrap();
    for (i, &b) in bytes.iter().enumerate() {
        memory[MEMORY_LEN - 1 - (addr + i)] = b;
    }
}

fn read_wasm(addr: usize, len: usize) -> Vec<u8> {
    let memory = MEMORY.lock().unwrap();
    (0..len)
        .map(|i| memory[MEMORY_LEN - 1 - (addr + i)])
        .collect()
}

#[test]
fn the_host_imports_report_the_engine_tables() {
    let _serial = SERIAL.lock().unwrap();
    let instance = std::ptr::null_mut();
    // SAFETY: the imports ignore the instance pointer and read the static memory above.
    let (mask, mask_high, core_version, missing) = unsafe {
        (
            module_mask_import(instance),
            module_mask_high_import(instance),
            module_version_import(instance, 0),
            module_version_import(instance, -1),
        )
    };
    assert_ne!(mask & 1, 0, "the core table is always present");
    assert_eq!(mask_high, 0, "no module past slot 31 is linked here");
    assert!(core_version > 0);
    assert_eq!(missing, 0);
    // SAFETY: as above.
    assert_eq!(unsafe { scratch_get_import(instance, 3) }, 0.0);
    // SAFETY: as above; a misaligned block is refused without touching memory.
    unsafe { register_scratch_import(instance, 3, 1 << 20) };
    assert!(ember_wasm2c::rt::scratch(ember_wasm2c::rt::memory()).is_none());
    // SAFETY: as above; an aligned block big enough for the scratch slots.
    unsafe { register_scratch_import(instance, 64, ember_wasm2c::SCRATCH_LEN as i32) };
    let scratch = ember_wasm2c::rt::scratch(ember_wasm2c::rt::memory())
        .expect("the registered scratch block");
    scratch.set(2, 1.5);
    assert_eq!(read_wasm(64 + 16, 8), 1.5f64.to_le_bytes());
    assert_eq!(OUT.lock().unwrap().len(), 0);
}

#[test]
fn wasi_imports_read_and_write_the_script_memory_little_endian() {
    let _serial = SERIAL.lock().unwrap();
    let instance = std::ptr::null_mut();
    // SAFETY: the imports ignore the instance pointer and read the static memory above.
    assert_eq!(
        unsafe { random_get_import(instance, 2000, 64) },
        ember_wasm2c::wasi::ESUCCESS
    );
    assert!(read_wasm(2000, 64).iter().any(|&b| b != 0));
    // SAFETY: as above.
    assert_eq!(
        unsafe { random_get_import(instance, MEMORY_LEN as u32 - 8, 64) },
        ember_wasm2c::wasi::EFAULT
    );

    // SAFETY: as above.
    assert_eq!(
        unsafe { clock_time_get_import(instance, 0, 0, 2100) },
        ember_wasm2c::wasi::ESUCCESS
    );
    let nanos = u64::from_le_bytes(read_wasm(2100, 8).try_into().unwrap());
    assert!(nanos > 0);

    write_wasm(2200, b"ok\n");
    write_wasm(2300, &[2200u32.to_le_bytes(), 3u32.to_le_bytes()].concat());
    // SAFETY: as above.
    assert_eq!(
        unsafe { fd_write_import(instance, 1, 2300, 1, 2400) },
        ember_wasm2c::wasi::ESUCCESS
    );
    assert_eq!(read_wasm(2400, 4), 3u32.to_le_bytes());
    // SAFETY: as above.
    assert_eq!(
        unsafe { (fd_close_import(instance, 1), fd_close_import(instance, 9)) },
        (ember_wasm2c::wasi::ESUCCESS, ember_wasm2c::wasi::EBADF)
    );
}
