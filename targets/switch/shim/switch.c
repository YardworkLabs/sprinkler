// libnx calls the shell needs that are inline functions or macros in libnx's headers, so Rust cannot
// call them directly.
#include <malloc.h>
#include <string.h>
#include <unistd.h>
#include <switch.h>

#define PLAYERS 8

static PadState pads[PLAYERS];

void esw_debug(const char *line, size_t len)
{
    svcOutputDebugString(line, len);
}

u32 esw_init(void)
{
    // A failed mount leaves the game without assets; the shell says so and runs on.
    return romfsInit();
}

void esw_exit(void)
{
    romfsExit();
}

u32 esw_sockets_init(void)
{
    return socketInitializeDefault();
}

void esw_sockets_exit(void)
{
    socketExit();
}

bool esw_main_loop(void)
{
    return appletMainLoop();
}

bool esw_docked(void)
{
    return appletGetOperationMode() == AppletOperationMode_Console;
}

bool esw_focused(void)
{
    return appletGetFocusState() == AppletFocusState_InFocus;
}

void *esw_window(u32 width, u32 height)
{
    NWindow *win = nwindowGetDefault();
    return R_SUCCEEDED(nwindowSetDimensions(win, width, height)) ? win : NULL;
}

struct esw_pad {
    u64 buttons;
    s32 sticks[4];
    u32 style;
};

struct esw_input {
    struct esw_pad pads[PLAYERS];
    u32 touches;
    u32 ids[16];
    u32 x[16];
    u32 y[16];
};

void esw_input_init(void)
{
    padConfigureInput(PLAYERS, HidNpadStyleSet_NpadStandard);
    // Handheld mode counts as player 1, like padInitializeDefault.
    padInitialize(&pads[0], HidNpadIdType_No1, HidNpadIdType_Handheld);
    for (u32 i = 1; i < PLAYERS; i++)
        padInitialize(&pads[i], HidNpadIdType_No1 + i);
    hidInitializeTouchScreen();
}

void esw_input(struct esw_input *out)
{
    for (u32 i = 0; i < PLAYERS; i++) {
        PadState *pad = &pads[i];
        struct esw_pad *dst = &out->pads[i];
        padUpdate(pad);
        dst->style = padIsConnected(pad) ? padGetStyleSet(pad) : 0;
        dst->buttons = padGetButtons(pad);
        HidAnalogStickState left = padGetStickPos(pad, 0), right = padGetStickPos(pad, 1);
        dst->sticks[0] = left.x;
        dst->sticks[1] = left.y;
        dst->sticks[2] = right.x;
        dst->sticks[3] = right.y;
    }
    HidTouchScreenState touch = {0};
    out->touches = 0;
    if (hidGetTouchScreenStates(&touch, 1) == 1) {
        u32 count = touch.count < 16 ? touch.count : 16;
        for (u32 i = 0; i < count; i++) {
            out->ids[i] = touch.touches[i].finger_id;
            out->x[i] = touch.touches[i].x;
            out->y[i] = touch.touches[i].y;
        }
        out->touches = count;
    }
}

// audout plays buffers whose memory and size are 0x1000-aligned; the shell hands over one buffer of
// PCM at a time and this keeps a few queued.
#define AUDIO_BUFFERS 3
#define AUDIO_BUFFER_SIZE 0x1000

static AudioOutBuffer audio_buffers[AUDIO_BUFFERS];
static u8 audio_data[AUDIO_BUFFERS][AUDIO_BUFFER_SIZE] __attribute__((aligned(0x1000)));
static u32 audio_queued;

u32 esw_audio_open(u32 *sample_rate, u32 *channels)
{
    Result rc = audoutInitialize();
    if (R_FAILED(rc))
        return rc;
    rc = audoutStartAudioOut();
    if (R_FAILED(rc)) {
        audoutExit();
        return rc;
    }
    *sample_rate = audoutGetSampleRate();
    *channels = audoutGetChannelCount();
    audio_queued = 0;
    return 0;
}

u32 esw_audio_output(const s16 *pcm, u32 bytes)
{
    AudioOutBuffer *buffer;
    if (audio_queued < AUDIO_BUFFERS) {
        buffer = &audio_buffers[audio_queued++];
    } else {
        u32 released = 0;
        buffer = NULL;
        Result rc = audoutWaitPlayFinish(&buffer, &released, UINT64_MAX);
        if (R_FAILED(rc))
            return rc;
        if (!released || !buffer)
            return MAKERESULT(Module_Libnx, LibnxError_BadInput);
    }
    u32 size = bytes < AUDIO_BUFFER_SIZE ? bytes : AUDIO_BUFFER_SIZE;
    void *data = audio_data[buffer - audio_buffers];
    memcpy(data, pcm, size);
    buffer->next = NULL;
    buffer->buffer = data;
    buffer->buffer_size = AUDIO_BUFFER_SIZE;
    buffer->data_size = size;
    buffer->data_offset = 0;
    return audoutAppendAudioOutBuffer(buffer);
}

void esw_audio_close(void)
{
    audoutStopAudioOut();
    audoutExit();
}

extern char *fake_heap_end;

// libnx maps the whole heap at start, so the kernel counts it all as used. Free is the part malloc has
// not reached yet plus its free list.
u64 esw_heap_free(void)
{
    struct mallinfo info = mallinfo();
    return (u64)(fake_heap_end - (char *)sbrk(0)) + info.fordblks;
}
