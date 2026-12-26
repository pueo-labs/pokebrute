#include <mgba/core/core.h>
#include <mgba/core/log.h>
#include <mgba-util/audio-buffer.h>
#include <mgba-util/audio-resampler.h>
#include <mgba-util/vfs.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define PB_API __declspec(dllexport)
#else
#define PB_API __attribute__((visibility("default")))
#endif

/* The larger of the two screens; a Game Boy frame uses the first 160x144. */
#define PB_MAX_PIXELS (240 * 160)
/* 2026-01-01T12:00:00Z in milliseconds. The cartridge clock starts here and
 * advances with emulated frames, so runs and checkpoints are reproducible. */
#define PB_RTC_EPOCH_MS 1767268800000LL
#define PB_MAX_FRAMES 7200
#define PB_WRAM_BYTES 0x2000
#define PB_HRAM_BYTES 0x7f
#define PB_EWRAM_BYTES 0x40000
#define PB_IWRAM_BYTES 0x8000
/* mGBA region ids for getMemoryBlock on a Game Boy Advance. */
#define PB_EWRAM_REGION 2
#define PB_IWRAM_REGION 3
/* Stereo frames held between reads: about 1.4 s at 48 kHz. */
#define PB_AUDIO_FRAMES 65536
/* Resampler output taken per pass; larger than one frame at 192 kHz. */
#define PB_RESAMPLED_FRAMES 8192

/* pb_create flag: no video buffer, so mGBA selects its dummy renderer. The
 * emulated LCD registers, VRAM, and OAM are unaffected; pixels are not drawn. */
#define PB_HEADLESS 1u
/* pb_create flag: the ROM is a Game Boy Advance game. The caller has already
 * identified the ROM by hash, so the platform is never guessed from it. */
#define PB_GBA 2u

/* What differs between the two platforms. Everything else is shared. */
struct pb_platform {
    enum mPlatform id;
    unsigned width, height;
    size_t rom_min, rom_max;
    size_t save_size;
    size_t state_size;
    /* First word of a state: mGBA's magic plus its format version. */
    uint32_t state_magic;
    size_t memory_size;
};
static const struct pb_platform platforms[2] = {
    { mPLATFORM_GB, 160, 144, 0x100000, 0x200000, 0x8000, 0x11800, 0x00400003u,
      PB_WRAM_BYTES + PB_HRAM_BYTES },
    { mPLATFORM_GBA, 240, 160, 0x1000000, 0x1000000, 0x20000, 0x61000, 0x0100000Bu,
      PB_EWRAM_BYTES + PB_IWRAM_BYTES },
};

struct pb_runtime {
    struct mCore* core;
    const struct pb_platform* platform;
    int headless;
    int audio_enabled;
    /* Resamples the core's native-rate output to the host rate. */
    struct mAudioResampler resampler;
    struct mAudioBuffer resampled;
    /* The core rate the resampler was last given. */
    unsigned audio_source;
    size_t audio_frames;
    int16_t audio[PB_AUDIO_FRAMES * 2];
    mColor pixels[PB_MAX_PIXELS];
};

/* stdout belongs exclusively to the framed worker protocol. */
static void quiet_log(struct mLogger* logger, int category, enum mLogLevel level,
                      const char* format, va_list args) {
    (void)logger; (void)category; (void)level; (void)format; (void)args;
}
static struct mLogger logger = { .log = quiet_log };

#define PB_KEY_MASK 0x03FFu
#define PB_GB_KEY_MASK 0x00FFu

PB_API unsigned pb_abi_version(void) { return 7; }

PB_API void pb_destroy(struct pb_runtime* runtime) {
    if (!runtime) return;
    mAudioResamplerDeinit(&runtime->resampler);
    mAudioBufferDeinit(&runtime->resampled);
    if (runtime->core) {
        mCoreConfigDeinit(&runtime->core->config);
        runtime->core->deinit(runtime->core);
    }
    free(runtime);
}

static void drain_audio(struct pb_runtime* runtime) {
    mAudioBufferClear(runtime->core->getAudioBuffer(runtime->core));
    mAudioBufferClear(&runtime->resampled);
    runtime->resampler.timestamp = 0;
    runtime->audio_frames = 0;
}

/* The core's buffer drops samples once full, so resample into the runtime
 * buffer after every frame. On overflow the oldest audio is discarded so
 * playback stays current. */
static void collect_audio(struct pb_runtime* runtime) {
    /* A Game Boy Advance game sets its own output rate while it starts, and a
     * restored state brings the rate it was saved with. */
    unsigned source = runtime->core->audioSampleRate(runtime->core);
    if (source != runtime->audio_source) {
        mAudioResamplerSetSource(&runtime->resampler, runtime->core->getAudioBuffer(runtime->core),
                                 source, true);
        runtime->audio_source = source;
    }
    for (;;) {
        mAudioResamplerProcess(&runtime->resampler);
        size_t count = mAudioBufferAvailable(&runtime->resampled);
        if (count == 0) return;
        if (runtime->audio_frames + count > PB_AUDIO_FRAMES) {
            size_t discard = runtime->audio_frames + count - PB_AUDIO_FRAMES;
            memmove(runtime->audio, runtime->audio + discard * 2,
                    (runtime->audio_frames - discard) * 2 * sizeof(int16_t));
            runtime->audio_frames -= discard;
        }
        size_t read = mAudioBufferRead(&runtime->resampled,
                                       runtime->audio + runtime->audio_frames * 2, count);
        if (read == 0) return;
        runtime->audio_frames += read;
    }
}

PB_API struct pb_runtime* pb_create(const unsigned char* rom, size_t rom_size,
                                    const unsigned char* save, size_t save_size,
                                    unsigned flags) {
    if (flags & ~(PB_HEADLESS | PB_GBA)) return NULL;
    const struct pb_platform* platform = &platforms[(flags & PB_GBA) != 0];
    if (!rom || rom_size < platform->rom_min || rom_size > platform->rom_max ||
        (rom_size & (rom_size - 1)) || !save || save_size != platform->save_size) return NULL;
    mLogSetDefaultLogger(&logger);
    struct pb_runtime* runtime = calloc(1, sizeof(*runtime));
    if (!runtime) return NULL;
    runtime->platform = platform;
    runtime->core = mCoreCreate(platform->id);
    if (!runtime->core) { free(runtime); return NULL; }
    if (!runtime->core->init(runtime->core)) { free(runtime->core); free(runtime); return NULL; }
    mAudioBufferInit(&runtime->resampled, PB_RESAMPLED_FRAMES, 2);
    mAudioResamplerInit(&runtime->resampler, mINTERPOLATOR_SINC);
    mCoreInitConfig(runtime->core, NULL);
    mCoreConfigSetDefaultIntValue(&runtime->core->config, "logLevel", 0);
    /* Full-scale output; without a config file mGBA's master volume maps to 0. */
    mCoreConfigSetDefaultIntValue(&runtime->core->config, "volume", 0x100);
    mCoreConfigSetDefaultIntValue(&runtime->core->config, "mute", 0);
    /* A Game Boy cartridge with Super Game Boy support (Red, Blue) would
     * otherwise run as a Super Game Boy, whose 256x224 border frame is not the
     * 160x144 screen. Run it, and a plain Game Boy cartridge, on a Game Boy
     * Color, as Color-capable cartridges (Yellow, Crystal) already run. */
    mCoreConfigSetDefaultValue(&runtime->core->config, "sgb.model", "CGB");
    mCoreConfigSetDefaultValue(&runtime->core->config, "gb.model", "CGB");
    if (platform->id == mPLATFORM_GBA) {
        /* No BIOS file: the engine's built-in calls are used. Idle-loop
         * detection changes emulated state, so it stays off. These are not set
         * for a Game Boy, where skipBios would run mGBA's startup a second
         * time and give Red and Blue an original Game Boy's registers. */
        mCoreConfigSetDefaultIntValue(&runtime->core->config, "useBios", 0);
        mCoreConfigSetDefaultIntValue(&runtime->core->config, "skipBios", 1);
        mCoreConfigSetDefaultValue(&runtime->core->config, "idleOptimization", "ignore");
    }
    /* Map only these explicit defaults. mCoreLoadConfig would also read a user's
     * installed mGBA configuration (BIOS, model, buffers) and change emulation. */
    mCoreLoadForeignConfig(runtime->core, &runtime->core->config);
    runtime->headless = (flags & PB_HEADLESS) != 0;
    /* The renderer is chosen at reset: no buffer selects the dummy renderer. */
    if (!runtime->headless)
        runtime->core->setVideoBuffer(runtime->core, runtime->pixels, platform->width);
    struct VFile* rom_file = VFileMemChunk(rom, rom_size);
    if (!rom_file || !runtime->core->loadROM(runtime->core, rom_file)) {
        if (rom_file) rom_file->close(rom_file);
        pb_destroy(runtime); return NULL;
    }
    struct VFile* save_file = VFileMemChunk(save, save_size);
    if (!save_file || !runtime->core->loadSave(runtime->core, save_file)) {
        if (save_file) save_file->close(save_file);
        pb_destroy(runtime); return NULL;
    }
    /* Never read host time: pin MBC3 clocks to a frame-driven fixed epoch. */
    runtime->core->rtc.override = RTC_FAKE_EPOCH;
    runtime->core->rtc.value = PB_RTC_EPOCH_MS;
    runtime->core->reset(runtime->core);
    unsigned width, height;
    runtime->core->currentVideoSize(runtime->core, &width, &height);
    if (width != platform->width || height != platform->height || sizeof(mColor) != 4 ||
        runtime->core->stateSize(runtime->core) != platform->state_size) {
        pb_destroy(runtime); return NULL;
    }
    return runtime;
}

/* Run up to PB_MAX_FRAMES frames with one key mask per frame (A=0..Down=7,
 * R=8, L=9). A null RGBA pointer skips pixel conversion; emulation is
 * identical either way. */
PB_API int pb_run(struct pb_runtime* runtime, const uint16_t* keys, unsigned frames,
                  unsigned char* rgba, size_t length) {
    if (!runtime || !keys || frames == 0 || frames > PB_MAX_FRAMES) return 0;
    const size_t pixels = (size_t)runtime->platform->width * runtime->platform->height;
    if (rgba && (runtime->headless || length != pixels * 4)) return 0;
    for (unsigned frame = 0; frame < frames; ++frame) {
        if (keys[frame] & ~PB_KEY_MASK) return 0;
    }
    const uint16_t active_mask =
        runtime->platform->id == mPLATFORM_GBA ? PB_KEY_MASK : PB_GB_KEY_MASK;
    for (unsigned frame = 0; frame < frames; ++frame) {
        runtime->core->setKeys(runtime->core, keys[frame] & active_mask);
        runtime->core->runFrame(runtime->core);
        if (runtime->audio_enabled) collect_audio(runtime);
        else drain_audio(runtime);
    }
    runtime->core->setKeys(runtime->core, 0);
    if (rgba) {
        for (size_t pixel = 0; pixel < pixels; ++pixel) {
            mColor color = runtime->pixels[pixel];
            rgba[pixel * 4] = color & 255;
            rgba[pixel * 4 + 1] = (color >> 8) & 255;
            rgba[pixel * 4 + 2] = (color >> 16) & 255;
            rgba[pixel * 4 + 3] = 255;
        }
    }
    return 1;
}

/* 0 disables audio capture; otherwise the core's output is resampled to this rate. */
PB_API int pb_audio_configure(struct pb_runtime* runtime, unsigned rate) {
    if (!runtime || (rate != 0 && (rate < 8000 || rate > 192000))) return 0;
    if (rate) {
        runtime->audio_source = runtime->core->audioSampleRate(runtime->core);
        mAudioResamplerSetSource(&runtime->resampler, runtime->core->getAudioBuffer(runtime->core),
                                 runtime->audio_source, true);
        mAudioResamplerSetDestination(&runtime->resampler, &runtime->resampled, rate);
    }
    drain_audio(runtime);
    runtime->audio_enabled = rate != 0;
    return 1;
}

/* Move up to max_frames of the oldest buffered interleaved stereo samples;
 * returns frames written. */
PB_API size_t pb_audio_read(struct pb_runtime* runtime, int16_t* samples, size_t max_frames) {
    if (!runtime || !samples || !runtime->audio_enabled) return 0;
    size_t count = runtime->audio_frames < max_frames ? runtime->audio_frames : max_frames;
    memcpy(samples, runtime->audio, count * 2 * sizeof(int16_t));
    memmove(runtime->audio, runtime->audio + count * 2,
            (runtime->audio_frames - count) * 2 * sizeof(int16_t));
    runtime->audio_frames -= count;
    return count;
}

/* Copy WRAM bank 0 (C000-CFFF), WRAM bank 1 (D000-DFFF), then HRAM
 * (FF80-FFFE) without bus side effects. rawRead8 reads backing arrays rather
 * than IO handlers. Bank 1 is read explicitly so a Game Boy Color game that
 * switches WRAMX banks still yields the same, symbol-addressed layout.
 * On a Game Boy Advance: EWRAM (02000000) then IWRAM (03000000), whole. */
PB_API int pb_read_memory(struct pb_runtime* runtime, unsigned char* out, size_t length) {
    if (!runtime || !out || length != runtime->platform->memory_size) return 0;
    if (runtime->platform->id == mPLATFORM_GBA) {
        size_t ewram = 0, iwram = 0;
        const void* wide = runtime->core->getMemoryBlock(runtime->core, PB_EWRAM_REGION, &ewram);
        const void* fast = runtime->core->getMemoryBlock(runtime->core, PB_IWRAM_REGION, &iwram);
        if (!wide || !fast || ewram != PB_EWRAM_BYTES || iwram != PB_IWRAM_BYTES) return 0;
        memcpy(out, wide, PB_EWRAM_BYTES);
        memcpy(out + PB_EWRAM_BYTES, fast, PB_IWRAM_BYTES);
        return 1;
    }
    for (unsigned offset = 0; offset < PB_WRAM_BYTES; ++offset) {
        int segment = offset < 0x1000 ? -1 : 1;
        out[offset] = (unsigned char)runtime->core->rawRead8(runtime->core, 0xC000 + offset, segment);
    }
    for (unsigned offset = 0; offset < PB_HRAM_BYTES; ++offset) {
        out[PB_WRAM_BYTES + offset] =
            (unsigned char)runtime->core->rawRead8(runtime->core, 0xFF80 + offset, -1);
    }
    return 1;
}

/* A ROM byte, by offset from the start of the cartridge's address space. */
PB_API unsigned pb_read8(struct pb_runtime* runtime, unsigned address) {
    if (runtime && runtime->platform->id == mPLATFORM_GBA) {
        return address < runtime->platform->rom_max
                   ? runtime->core->rawRead8(runtime->core, 0x08000000u + address, -1) : 0;
    }
    return runtime && address <= 0x7FFF ? runtime->core->rawRead8(runtime->core, address, -1) : 0;
}

PB_API int pb_save(struct pb_runtime* runtime, unsigned char* buffer, size_t length) {
    if (!runtime || !buffer || length != runtime->platform->save_size) return 0;
    void* cloned = NULL;
    size_t size = runtime->core->savedataClone(runtime->core, &cloned);
    /* MBC3 saves may carry a 48-byte clock footer after the cartridge SRAM;
     * only the SRAM is returned. */
    int valid = cloned && size >= length;
    if (valid) memcpy(buffer, cloned, length);
    free(cloned);
    return valid;
}

PB_API size_t pb_state_size(unsigned flags) {
    return platforms[(flags & PB_GBA) != 0].state_size;
}

/* Raw core state only. SRAM is a separate artifact; the Named state API is
 * avoided because loading its embedded SRAM silently masks live save data. */
PB_API int pb_state_save(struct pb_runtime* runtime, unsigned char* state, size_t length) {
    if (!runtime || !state || length != runtime->platform->state_size) return 0;
    return runtime->core->saveState(runtime->core, state) ? 1 : 0;
}

static uint32_t read_le32(const unsigned char* bytes) {
    return (uint32_t)bytes[0] | ((uint32_t)bytes[1] << 8) | ((uint32_t)bytes[2] << 16) |
           ((uint32_t)bytes[3] << 24);
}

/* Restore core state and SRAM together. Requires the exact state format; on
 * any failure the previous state and SRAM are reinstated. */
PB_API int pb_state_load(struct pb_runtime* runtime, const unsigned char* state, size_t length,
                         const unsigned char* save, size_t save_length) {
    if (!runtime || !state || length != runtime->platform->state_size || !save ||
        save_length != runtime->platform->save_size ||
        read_le32(state) != runtime->platform->state_magic) return 0;
    unsigned char* previous_state = malloc(length);
    unsigned char* previous_save = malloc(save_length);
    int ok = previous_state && previous_save &&
             pb_state_save(runtime, previous_state, length) &&
             pb_save(runtime, previous_save, save_length);
    if (ok) {
        /* The save must also read back: a state can name another save chip,
         * after which neither saving nor restoring would work. */
        unsigned char* loaded_save = malloc(save_length);
        ok = loaded_save && runtime->core->loadState(runtime->core, state) &&
             runtime->core->savedataRestore(runtime->core, save, save_length, true) &&
             pb_save(runtime, loaded_save, save_length);
        free(loaded_save);
        if (!ok) {
            runtime->core->loadState(runtime->core, previous_state);
            runtime->core->savedataRestore(runtime->core, previous_save, save_length, true);
        }
        drain_audio(runtime);
    }
    free(previous_state);
    free(previous_save);
    return ok;
}

/* Engine identity recorded with every checkpoint. */
PB_API const char* pb_engine(void) { return "mgba-0.11.0+" PB_ENGINE_REVISION; }
