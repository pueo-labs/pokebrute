#include <mgba/core/core.h>
#include <mgba/core/blip_buf.h>
#include <mgba/core/log.h>
#include <mgba-util/vfs.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define PB_API __declspec(dllexport)
#else
#define PB_API __attribute__((visibility("default")))
#endif

struct pb_runtime {
    struct mCore* core;
    color_t pixels[160 * 144];
};

/* stdout belongs exclusively to the framed worker protocol. */
static void quiet_log(struct mLogger* logger, int category, enum mLogLevel level,
                      const char* format, va_list args) {
    (void)logger; (void)category; (void)level; (void)format; (void)args;
}
static struct mLogger logger = { .log = quiet_log };

PB_API unsigned pb_abi_version(void) { return 1; }

PB_API void pb_destroy(struct pb_runtime* runtime) {
    if (!runtime) return;
    if (runtime->core) {
        mCoreConfigDeinit(&runtime->core->config);
        runtime->core->deinit(runtime->core);
    }
    free(runtime);
}

PB_API struct pb_runtime* pb_create(const unsigned char* rom, size_t rom_size,
                                    const unsigned char* save, size_t save_size) {
    if (!rom || rom_size != 1048576 || !save || save_size != 32768) return NULL;
    mLogSetDefaultLogger(&logger);
    struct pb_runtime* runtime = calloc(1, sizeof(*runtime));
    if (!runtime) return NULL;
    runtime->core = mCoreCreate(mPLATFORM_GB);
    if (!runtime->core) { free(runtime); return NULL; }
    if (!runtime->core->init(runtime->core)) { free(runtime->core); free(runtime); return NULL; }
    mCoreInitConfig(runtime->core, NULL);
    mCoreConfigSetDefaultIntValue(&runtime->core->config, "logLevel", 0);
    mCoreLoadConfig(runtime->core);
    runtime->core->setVideoBuffer(runtime->core, runtime->pixels, 160);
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
    runtime->core->reset(runtime->core);
    unsigned width, height;
    runtime->core->desiredVideoDimensions(runtime->core, &width, &height);
    if (width != 160 || height != 144 || sizeof(color_t) != 4) { pb_destroy(runtime); return NULL; }
    return runtime;
}

PB_API int pb_step(struct pb_runtime* runtime, unsigned keys, unsigned frames,
                   unsigned char* rgba, size_t length) {
    if (!runtime || keys > 255 || frames > 120 || !rgba || length != 160 * 144 * 4) return 0;
    runtime->core->setKeys(runtime->core, keys);
    for (unsigned frame = 0; frame < frames; ++frame) {
        runtime->core->runFrame(runtime->core);
        /* Audio playback is a later integration gate. Drain its bounded buffers. */
        blip_clear(runtime->core->getAudioChannel(runtime->core, 0));
        blip_clear(runtime->core->getAudioChannel(runtime->core, 1));
    }
    runtime->core->setKeys(runtime->core, 0);
    for (size_t pixel = 0; pixel < 160 * 144; ++pixel) {
        color_t color = runtime->pixels[pixel];
        rgba[pixel * 4] = color & 255;
        rgba[pixel * 4 + 1] = (color >> 8) & 255;
        rgba[pixel * 4 + 2] = (color >> 16) & 255;
        rgba[pixel * 4 + 3] = 255;
    }
    return 1;
}

PB_API unsigned pb_read8(struct pb_runtime* runtime, unsigned address) {
    return runtime && address <= 65535 ? runtime->core->busRead8(runtime->core, address) : 0;
}

PB_API int pb_save(struct pb_runtime* runtime, unsigned char* buffer, size_t length) {
    if (!runtime || !buffer || length != 32768) return 0;
    void* cloned = NULL;
    size_t size = runtime->core->savedataClone(runtime->core, &cloned);
    int valid = cloned && size == length;
    if (valid) memcpy(buffer, cloned, length);
    free(cloned);
    return valid;
}
