#include <mgba/core/core.h>
#include <mgba/core/blip_buf.h>
#include <mgba/core/log.h>
#include <mgba-util/vfs.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define PB_API __declspec(dllexport)
#else
#define PB_API __attribute__((visibility("default")))
#endif

#define PB_WIDTH 160
#define PB_HEIGHT 144
#define PB_ROM_MIN 1048576
#define PB_ROM_MAX 2097152
/* 2026-01-01T12:00:00Z in milliseconds. The cartridge clock starts here and
 * advances with emulated frames, so runs and checkpoints are reproducible. */
#define PB_RTC_EPOCH_MS 1767268800000LL
#define PB_SAVE_SIZE 32768
#define PB_STATE_SIZE 0x11800
#define PB_STATE_MAGIC 0x00400003u
#define PB_MAX_FRAMES 7200
#define PB_WRAM_BYTES 0x2000
#define PB_HRAM_BYTES 0x7f
#define PB_BLIP_CAPACITY 8192
/* Stereo frames held between reads: about 1.4 s at 48 kHz. */
#define PB_AUDIO_FRAMES 65536

/* pb_create flag: no video buffer, so mGBA selects its dummy renderer. The
 * emulated LCD registers, VRAM, and OAM are unaffected; pixels are not drawn. */
#define PB_HEADLESS 1u

struct pb_runtime {
    struct mCore* core;
    int headless;
    int audio_enabled;
    size_t audio_frames;
    int16_t audio[PB_AUDIO_FRAMES * 2];
    color_t pixels[PB_WIDTH * PB_HEIGHT];
};

/* stdout belongs exclusively to the framed worker protocol. */
static void quiet_log(struct mLogger* logger, int category, enum mLogLevel level,
                      const char* format, va_list args) {
    (void)logger; (void)category; (void)level; (void)format; (void)args;
}
static struct mLogger logger = { .log = quiet_log };

PB_API unsigned pb_abi_version(void) { return 4; }

PB_API void pb_destroy(struct pb_runtime* runtime) {
    if (!runtime) return;
    if (runtime->core) {
        mCoreConfigDeinit(&runtime->core->config);
        runtime->core->deinit(runtime->core);
    }
    free(runtime);
}

static void drain_audio(struct pb_runtime* runtime) {
    blip_clear(runtime->core->getAudioChannel(runtime->core, 0));
    blip_clear(runtime->core->getAudioChannel(runtime->core, 1));
    runtime->audio_frames = 0;
}

/* blip_buf stops accepting samples once PB_BLIP_CAPACITY are pending, so move
 * them into the runtime buffer after every frame. On overflow the oldest
 * audio is discarded so playback stays current. */
static void collect_audio(struct pb_runtime* runtime) {
    struct blip_t* left = runtime->core->getAudioChannel(runtime->core, 0);
    struct blip_t* right = runtime->core->getAudioChannel(runtime->core, 1);
    int available = blip_samples_avail(left);
    if (available > blip_samples_avail(right)) available = blip_samples_avail(right);
    if (available <= 0) return;
    size_t count = (size_t)available;
    if (count > PB_AUDIO_FRAMES) count = PB_AUDIO_FRAMES;
    if (runtime->audio_frames + count > PB_AUDIO_FRAMES) {
        size_t discard = runtime->audio_frames + count - PB_AUDIO_FRAMES;
        memmove(runtime->audio, runtime->audio + discard * 2,
                (runtime->audio_frames - discard) * 2 * sizeof(int16_t));
        runtime->audio_frames -= discard;
    }
    int16_t* target = runtime->audio + runtime->audio_frames * 2;
    blip_read_samples(left, target, (int)count, 1);
    blip_read_samples(right, target + 1, (int)count, 1);
    runtime->audio_frames += count;
}

PB_API struct pb_runtime* pb_create(const unsigned char* rom, size_t rom_size,
                                    const unsigned char* save, size_t save_size,
                                    unsigned flags) {
    if (!rom || rom_size < PB_ROM_MIN || rom_size > PB_ROM_MAX || (rom_size & (rom_size - 1)) ||
        !save || save_size != PB_SAVE_SIZE ||
        (flags & ~PB_HEADLESS)) return NULL;
    mLogSetDefaultLogger(&logger);
    struct pb_runtime* runtime = calloc(1, sizeof(*runtime));
    if (!runtime) return NULL;
    runtime->core = mCoreCreate(mPLATFORM_GB);
    if (!runtime->core) { free(runtime); return NULL; }
    if (!runtime->core->init(runtime->core)) { free(runtime->core); free(runtime); return NULL; }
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
    /* Map only these explicit defaults. mCoreLoadConfig would also read a user's
     * installed mGBA configuration (BIOS, model, buffers) and change emulation. */
    mCoreLoadForeignConfig(runtime->core, &runtime->core->config);
    runtime->headless = (flags & PB_HEADLESS) != 0;
    /* The renderer is chosen at reset: no buffer selects the dummy renderer. */
    if (!runtime->headless) runtime->core->setVideoBuffer(runtime->core, runtime->pixels, PB_WIDTH);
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
    runtime->core->desiredVideoDimensions(runtime->core, &width, &height);
    if (width != PB_WIDTH || height != PB_HEIGHT || sizeof(color_t) != 4 ||
        runtime->core->stateSize(runtime->core) != PB_STATE_SIZE) {
        pb_destroy(runtime); return NULL;
    }
    return runtime;
}

/* Run up to PB_MAX_FRAMES frames with one key mask per frame. A null RGBA
 * pointer skips pixel conversion; emulation is identical either way. */
PB_API int pb_run(struct pb_runtime* runtime, const unsigned char* keys, unsigned frames,
                  unsigned char* rgba, size_t length) {
    if (!runtime || !keys || frames == 0 || frames > PB_MAX_FRAMES) return 0;
    if (rgba && (runtime->headless || length != PB_WIDTH * PB_HEIGHT * 4)) return 0;
    for (unsigned frame = 0; frame < frames; ++frame) {
        runtime->core->setKeys(runtime->core, keys[frame]);
        runtime->core->runFrame(runtime->core);
        if (runtime->audio_enabled) collect_audio(runtime);
        else drain_audio(runtime);
    }
    runtime->core->setKeys(runtime->core, 0);
    if (rgba) {
        for (size_t pixel = 0; pixel < PB_WIDTH * PB_HEIGHT; ++pixel) {
            color_t color = runtime->pixels[pixel];
            rgba[pixel * 4] = color & 255;
            rgba[pixel * 4 + 1] = (color >> 8) & 255;
            rgba[pixel * 4 + 2] = (color >> 16) & 255;
            rgba[pixel * 4 + 3] = 255;
        }
    }
    return 1;
}

/* 0 disables audio capture; otherwise blip resamples directly to this rate. */
PB_API int pb_audio_configure(struct pb_runtime* runtime, unsigned rate) {
    if (!runtime || (rate != 0 && (rate < 8000 || rate > 192000))) return 0;
    drain_audio(runtime);
    runtime->audio_enabled = rate != 0;
    if (rate) {
        runtime->core->setAudioBufferSize(runtime->core, PB_BLIP_CAPACITY);
        for (int channel = 0; channel < 2; ++channel) {
            blip_set_rates(runtime->core->getAudioChannel(runtime->core, channel),
                           runtime->core->frequency(runtime->core), rate);
        }
    }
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
 * switches WRAMX banks still yields the same, symbol-addressed layout. */
PB_API int pb_read_memory(struct pb_runtime* runtime, unsigned char* out, size_t length) {
    if (!runtime || !out || length != PB_WRAM_BYTES + PB_HRAM_BYTES) return 0;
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

PB_API unsigned pb_read8(struct pb_runtime* runtime, unsigned address) {
    return runtime && address <= 0x7FFF ? runtime->core->rawRead8(runtime->core, address, -1) : 0;
}

PB_API int pb_save(struct pb_runtime* runtime, unsigned char* buffer, size_t length) {
    if (!runtime || !buffer || length != PB_SAVE_SIZE) return 0;
    void* cloned = NULL;
    size_t size = runtime->core->savedataClone(runtime->core, &cloned);
    /* MBC3 saves may carry a 48-byte clock footer after the cartridge SRAM;
     * only the SRAM is returned. */
    int valid = cloned && size >= length;
    if (valid) memcpy(buffer, cloned, length);
    free(cloned);
    return valid;
}

PB_API size_t pb_state_size(void) { return PB_STATE_SIZE; }

/* Raw core state only. SRAM is a separate artifact; the Named state API is
 * avoided because loading its embedded SRAM silently masks live save data. */
PB_API int pb_state_save(struct pb_runtime* runtime, unsigned char* state, size_t length) {
    if (!runtime || !state || length != PB_STATE_SIZE) return 0;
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
    if (!runtime || !state || length != PB_STATE_SIZE || !save || save_length != PB_SAVE_SIZE ||
        read_le32(state) != PB_STATE_MAGIC) return 0;
    unsigned char* previous_state = malloc(PB_STATE_SIZE);
    unsigned char* previous_save = malloc(PB_SAVE_SIZE);
    int ok = previous_state && previous_save &&
             pb_state_save(runtime, previous_state, PB_STATE_SIZE) &&
             pb_save(runtime, previous_save, PB_SAVE_SIZE);
    if (ok) {
        ok = runtime->core->loadState(runtime->core, state) &&
             runtime->core->savedataRestore(runtime->core, save, save_length, true);
        if (!ok) {
            runtime->core->loadState(runtime->core, previous_state);
            runtime->core->savedataRestore(runtime->core, previous_save, PB_SAVE_SIZE, true);
        }
        drain_audio(runtime);
    }
    free(previous_state);
    free(previous_save);
    return ok;
}

/* Engine identity recorded with every checkpoint. */
PB_API const char* pb_engine(void) { return "mgba-0.10.5+" PB_ENGINE_REVISION; }
