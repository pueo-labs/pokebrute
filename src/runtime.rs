use libloading::Library;
use pokebrute::{Result, game::Platform};
use std::{
    ffi::{CStr, c_char, c_void},
    marker::PhantomData,
    path::Path,
    ptr::NonNull,
    rc::Rc,
};

pub const ABI_VERSION: u32 = 7;
use pokebrute::protocol::KEY_MASK;

/// ABI and engine string from a bridge library, without loading a ROM.
pub struct BridgeInfo {
    pub abi: u32,
    pub engine: String,
}

/// Load the bridge and read its identity. Does not create an emulator core.
pub fn describe(path: &Path) -> Result<BridgeInfo> {
    // SAFETY: The path is the developer-built bridge. Only the version and
    // engine symbols are called; both return plain values with no handle.
    let library = unsafe { Library::new(path) }
        .map_err(|error| format!("Cannot load native bridge {}: {error}", path.display()))?;
    // SAFETY: pb_abi_version and pb_engine match native/bridge.c. The engine
    // pointer is a static NUL-terminated string. No emulator core is created.
    unsafe {
        let version = library
            .get::<unsafe extern "C" fn() -> u32>(b"pb_abi_version\0")
            .map_err(|error| format!("Cannot load native bridge {}: {error}", path.display()))?;
        let engine = library
            .get::<unsafe extern "C" fn() -> *const c_char>(b"pb_engine\0")
            .map_err(|error| format!("Cannot load native bridge {}: {error}", path.display()))?;
        let abi = version();
        let engine = CStr::from_ptr(engine())
            .to_str()
            .map_err(|error| format!("Native bridge engine string is not UTF-8: {error}"))?
            .to_owned();
        Ok(BridgeInfo { abi, engine })
    }
}

const HEADLESS: u32 = 1;
const GBA: u32 = 2;
pub const MAX_RUN_FRAMES: usize = pokebrute::protocol::MAX_RUN_FRAMES as usize;

type Create = unsafe extern "C" fn(*const u8, usize, *const u8, usize, u32) -> *mut c_void;
type Destroy = unsafe extern "C" fn(*mut c_void);
type Run = unsafe extern "C" fn(*mut c_void, *const u16, u32, *mut u8, usize) -> i32;
type AudioConfigure = unsafe extern "C" fn(*mut c_void, u32) -> i32;
type AudioRead = unsafe extern "C" fn(*mut c_void, *mut i16, usize) -> usize;
type ReadMemory = unsafe extern "C" fn(*mut c_void, *mut u8, usize) -> i32;
type Read8 = unsafe extern "C" fn(*mut c_void, u32) -> u32;
type Buffer = unsafe extern "C" fn(*mut c_void, *mut u8, usize) -> i32;
type StateLoad = unsafe extern "C" fn(*mut c_void, *const u8, usize, *const u8, usize) -> i32;

/// A single-thread owner of our pinned C bridge. The library outlives its handle.
pub struct Runtime {
    platform: Platform,
    handle: NonNull<c_void>,
    destroy: Destroy,
    run: Run,
    audio_configure: AudioConfigure,
    audio_read: AudioRead,
    read_memory: ReadMemory,
    read8: Read8,
    save: Buffer,
    state_save: Buffer,
    state_load: StateLoad,
    engine: String,
    _library: Library,
    _thread_bound: PhantomData<Rc<()>>,
}

impl Runtime {
    /// The console this handle emulates.
    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// Open the bridge. Headless runtimes use mGBA's dummy renderer and cannot
    /// return pixels; emulated state is identical.
    pub fn open(
        path: &Path,
        platform: Platform,
        rom: &[u8],
        save: &[u8],
        headless: bool,
    ) -> Result<Self> {
        // SAFETY: This developer-selected path must be the trusted bridge built from
        // native/CMakeLists.txt. ROMs never select executable libraries.
        let library = unsafe { Library::new(path)? };
        // SAFETY: Each signature below matches native/bridge.c for ABI version 7,
        // which is verified first. Copied function pointers stay valid because
        // the Library is stored in the returned Runtime and dropped after the handle.
        let runtime = unsafe {
            let version = library.get::<unsafe extern "C" fn() -> u32>(b"pb_abi_version\0")?;
            let found = version();
            if found != ABI_VERSION {
                return Err(format!(
                    "Unsupported native bridge ABI: this one is {found} and this program needs {ABI_VERSION}. Build the bridge again from the same source."
                )
                .into());
            }
            let mut flags = if headless { HEADLESS } else { 0 };
            if platform == Platform::GameBoyAdvance {
                flags |= GBA;
            }
            let state_size =
                library.get::<unsafe extern "C" fn(u32) -> usize>(b"pb_state_size\0")?;
            if state_size(flags) != platform.state_bytes() {
                return Err("Native bridge reports an unexpected checkpoint size".into());
            }
            let engine = library.get::<unsafe extern "C" fn() -> *const c_char>(b"pb_engine\0")?;
            // The bridge returns a static NUL-terminated string literal.
            let engine = CStr::from_ptr(engine()).to_str()?.to_owned();
            let create = *library.get::<Create>(b"pb_create\0")?;
            let destroy = *library.get::<Destroy>(b"pb_destroy\0")?;
            let run = *library.get::<Run>(b"pb_run\0")?;
            let audio_configure = *library.get::<AudioConfigure>(b"pb_audio_configure\0")?;
            let audio_read = *library.get::<AudioRead>(b"pb_audio_read\0")?;
            let read_memory = *library.get::<ReadMemory>(b"pb_read_memory\0")?;
            let read8 = *library.get::<Read8>(b"pb_read8\0")?;
            let save_fn = *library.get::<Buffer>(b"pb_save\0")?;
            let state_save = *library.get::<Buffer>(b"pb_state_save\0")?;
            let state_load = *library.get::<StateLoad>(b"pb_state_load\0")?;
            // Create last so no fallible lookup can leak the native handle.
            // pb_create copies both live slices into native memory and returns an
            // exclusively owned handle or null.
            let handle = NonNull::new(create(
                rom.as_ptr(),
                rom.len(),
                save.as_ptr(),
                save.len(),
                flags,
            ))
            .ok_or("The native core could not load this session")?;
            Self {
                platform,
                handle,
                destroy,
                run,
                audio_configure,
                audio_read,
                read_memory,
                read8,
                save: save_fn,
                state_save,
                state_load,
                engine,
                _library: library,
                _thread_bound: PhantomData,
            }
        };
        Ok(runtime)
    }

    pub fn engine(&self) -> &str {
        &self.engine
    }

    /// Run one frame per key mask (A=0..Down=7, R=8, L=9). Returns RGBA pixels only when requested.
    pub fn run(&mut self, keys: &[u16], video: bool) -> Result<Option<Vec<u8>>> {
        if keys.is_empty() || keys.len() > MAX_RUN_FRAMES {
            return Err("Frame schedule is empty or exceeds the run budget".into());
        }
        if keys.iter().any(|&mask| mask & !KEY_MASK != 0) {
            return Err("Frame schedule contains unsupported button bits".into());
        }
        let mut rgba = if video {
            vec![0; self.platform.frame_bytes()]
        } else {
            Vec::new()
        };
        let (pointer, length) = if video {
            (rgba.as_mut_ptr(), rgba.len())
        } else {
            (std::ptr::null_mut(), 0)
        };
        let frames = u32::try_from(keys.len())?;
        // SAFETY: The live handle is exclusively borrowed. `keys` holds exactly
        // the requested frame count; output is null or exactly one RGBA frame.
        if unsafe { (self.run)(self.handle.as_ptr(), keys.as_ptr(), frames, pointer, length) } != 1
        {
            return Err("Native frame execution failed".into());
        }
        Ok(video.then_some(rgba))
    }

    /// Zero disables capture; otherwise audio is resampled to this output rate.
    pub fn configure_audio(&mut self, rate: u32) -> Result<()> {
        // SAFETY: The handle is live and exclusively borrowed; the bridge validates rate.
        if unsafe { (self.audio_configure)(self.handle.as_ptr(), rate) } != 1 {
            return Err("Unsupported audio output rate".into());
        }
        Ok(())
    }

    /// Drain interleaved stereo samples, bounded by `max_frames`.
    pub fn read_audio(&mut self, max_frames: usize) -> Vec<i16> {
        let mut samples = vec![0; max_frames * 2];
        // SAFETY: The buffer has room for max_frames stereo frames; the bridge
        // writes at most that many and returns the count written.
        let frames =
            unsafe { (self.audio_read)(self.handle.as_ptr(), samples.as_mut_ptr(), max_frames) };
        samples.truncate(frames.min(max_frames) * 2);
        samples
    }

    /// Side-effect-free copy of WRAM then HRAM, or of EWRAM then IWRAM.
    pub fn read_memory(&mut self) -> Result<Vec<u8>> {
        let mut bytes = vec![0; self.platform.snapshot_bytes()];
        // SAFETY: The output buffer has exactly the size the bridge requires.
        if unsafe { (self.read_memory)(self.handle.as_ptr(), bytes.as_mut_ptr(), bytes.len()) } != 1
        {
            return Err("Native memory snapshot failed".into());
        }
        Ok(bytes)
    }

    /// First letter of the title in the cartridge header, read from the ROM
    /// the core has mapped, without bus side effects.
    pub fn title_byte(&mut self) -> u8 {
        let offset = self.platform.title_offset();
        // SAFETY: The handle is live and exclusively borrowed; the bridge bounds the address.
        unsafe { (self.read8)(self.handle.as_ptr(), offset.into()) as u8 }
    }

    pub fn save(&mut self) -> Result<Vec<u8>> {
        let mut save = vec![0; self.platform.save_bytes()];
        // SAFETY: The bridge copies SRAM into this exactly sized output buffer.
        if unsafe { (self.save)(self.handle.as_ptr(), save.as_mut_ptr(), save.len()) } != 1 {
            return Err("Native SRAM size is incompatible with the session game".into());
        }
        Ok(save)
    }

    /// Raw engine state without SRAM. Pair it with `save()` for a checkpoint.
    pub fn save_state(&mut self) -> Result<Vec<u8>> {
        let mut state = vec![0; self.platform.state_bytes()];
        // SAFETY: The buffer has exactly the fixed state size checked at open.
        if unsafe { (self.state_save)(self.handle.as_ptr(), state.as_mut_ptr(), state.len()) } != 1
        {
            return Err("Native checkpoint capture failed".into());
        }
        Ok(state)
    }

    /// Restore engine state and SRAM together; the bridge reinstates the
    /// previous pair if either half fails.
    pub fn load_state(&mut self, state: &[u8], save: &[u8]) -> Result<()> {
        if state.len() != self.platform.state_bytes() || save.len() != self.platform.save_bytes() {
            return Err("Checkpoint has the wrong size".into());
        }
        // SAFETY: Both slices are live, exactly sized, and only read by the bridge.
        let loaded = unsafe {
            (self.state_load)(
                self.handle.as_ptr(),
                state.as_ptr(),
                state.len(),
                save.as_ptr(),
                save.len(),
            )
        };
        if loaded != 1 {
            return Err("Native checkpoint restore failed".into());
        }
        Ok(())
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: This owner destroys its unique handle once while the library
        // is still loaded. Native deinitialization releases ROM/save allocations.
        unsafe { (self.destroy)(self.handle.as_ptr()) }
    }
}
