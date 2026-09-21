use libloading::Library;
use pokebrute::Result;
use std::{ffi::c_void, marker::PhantomData, path::Path, ptr::NonNull, rc::Rc};

pub use pokebrute::protocol::FRAME_BYTES as PIXELS;
type Create = unsafe extern "C" fn(*const u8, usize, *const u8, usize) -> *mut c_void;
type Destroy = unsafe extern "C" fn(*mut c_void);
type Step = unsafe extern "C" fn(*mut c_void, u32, u32, *mut u8, usize) -> i32;
type Read8 = unsafe extern "C" fn(*mut c_void, u32) -> u32;
type Save = unsafe extern "C" fn(*mut c_void, *mut u8, usize) -> i32;

/// A single-thread owner of our pinned C bridge. The library outlives its handle.
pub struct Runtime {
    handle: NonNull<c_void>,
    destroy: Destroy,
    step: Step,
    read8: Read8,
    save: Save,
    _library: Library,
    _thread_bound: PhantomData<Rc<()>>,
}

impl Runtime {
    pub fn open(path: &Path, rom: &[u8], save: &[u8]) -> Result<Self> {
        // SAFETY: This developer-selected path must be the trusted bridge built from
        // native/CMakeLists.txt. ROMs never select executable libraries. We retain
        // the Library for all symbol calls and check our versioned C ABI first.
        let (library, create, destroy, step, read8, save_fn) = unsafe {
            let library = Library::new(path)?;
            let version = library.get::<unsafe extern "C" fn() -> u32>(b"pb_abi_version\0")?;
            if version() != 1 {
                return Err("Unsupported native bridge ABI".into());
            }
            let create = *library.get::<Create>(b"pb_create\0")?;
            let destroy = *library.get::<Destroy>(b"pb_destroy\0")?;
            let step = *library.get::<Step>(b"pb_step\0")?;
            let read8 = *library.get::<Read8>(b"pb_read8\0")?;
            let save_fn = *library.get::<Save>(b"pb_save\0")?;
            (library, create, destroy, step, read8, save_fn)
        };
        // SAFETY: Both slices remain live for the call; pb_create copies their data
        // into native memory and returns an exclusively owned handle or null.
        let handle =
            NonNull::new(unsafe { create(rom.as_ptr(), rom.len(), save.as_ptr(), save.len()) })
                .ok_or("The native core could not load this session")?;
        Ok(Self {
            handle,
            destroy,
            step,
            read8,
            save: save_fn,
            _library: library,
            _thread_bound: PhantomData,
        })
    }

    pub fn step(&mut self, keys: u8, frames: u32) -> Result<Vec<u8>> {
        if frames > 120 {
            return Err("Frame budget exceeds 120".into());
        }
        let mut rgba = vec![0; PIXELS];
        // SAFETY: The live handle is exclusively borrowed; output has the exact
        // size required by the ABI and C writes no more than this buffer.
        if unsafe {
            (self.step)(
                self.handle.as_ptr(),
                keys.into(),
                frames,
                rgba.as_mut_ptr(),
                rgba.len(),
            )
        } != 1
        {
            return Err("Native frame execution failed".into());
        }
        Ok(rgba)
    }

    pub fn read8(&mut self, address: u16) -> u8 {
        // SAFETY: The handle is live, exclusively borrowed, and the address is 16 bit.
        unsafe { (self.read8)(self.handle.as_ptr(), address.into()) as u8 }
    }

    pub fn save(&mut self) -> Result<Vec<u8>> {
        let mut save = vec![0; pokebrute::game::SAVE_SIZE];
        // SAFETY: The bridge copies SRAM into this exactly sized output buffer.
        if unsafe { (self.save)(self.handle.as_ptr(), save.as_mut_ptr(), save.len()) } != 1 {
            return Err("Native SRAM size is incompatible with Yellow".into());
        }
        Ok(save)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: This owner destroys its unique handle once while the library
        // is still loaded. Native deinitialization releases ROM/save allocations.
        unsafe { (self.destroy)(self.handle.as_ptr()) }
    }
}
