#include <padscore/kpad.h>
#include <padscore/wpad.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include <vpad/input.h>

enum { PAD_NONE, PAD_GAMEPAD, PAD_PRO, PAD_CLASSIC, PAD_REMOTE };

typedef struct {
	uint8_t kind;
	uint32_t buttons;
	float sticks[4];
} EwiiuPad;

typedef struct {
	EwiiuPad pads[5];
	uint8_t touched;
	uint16_t touch[2];
} EwiiuInput;

void ewiiu_input_init(void) {
	KPADInit();
	WPADEnableURCC(TRUE);
}

void ewiiu_input_shutdown(void) {
	KPADShutdown();
}

static void gamepad(EwiiuPad* pad, uint8_t* touched, uint16_t* touch) {
	static VPADStatus last;
	static uint16_t at[2];
	static bool placed;
	VPADStatus status;
	VPADReadError error = VPAD_READ_SUCCESS;
	if (VPADRead(VPAD_CHAN_0, &status, 1, &error) > 0 && error == VPAD_READ_SUCCESS) {
		last = status;
	} else if (error == VPAD_READ_INVALID_CONTROLLER) {
		memset(&last, 0, sizeof last);
		memset(pad, 0, sizeof *pad);
		placed = false;
		*touched = 0;
		return;
	}
	pad->kind = PAD_GAMEPAD;
	pad->buttons = last.hold;
	float sticks[4] = {last.leftStick.x, last.leftStick.y, last.rightStick.x, last.rightStick.y};
	memcpy(pad->sticks, sticks, sizeof sticks);
	if (!last.tpNormal.touched) {
		placed = false;
	} else if (last.tpNormal.validity == VPAD_VALID) {
		VPADTouchData point;
		VPADGetTPCalibratedPoint(VPAD_CHAN_0, &point, &last.tpNormal);
		at[0] = point.x;
		at[1] = point.y;
		placed = true;
	}
	*touched = placed;
	touch[0] = at[0];
	touch[1] = at[1];
}

static void remote(KPADChan chan, EwiiuPad* pad) {
	static KPADStatus last[4];
	static uint8_t present[4];
	KPADStatus status;
	KPADError error = KPAD_ERROR_OK;
	if (KPADReadEx(chan, &status, 1, &error) > 0 && error == KPAD_ERROR_OK) {
		last[chan] = status;
		present[chan] = 1;
	} else if (error == KPAD_ERROR_INVALID_CONTROLLER) {
		present[chan] = 0;
	}
	memset(pad, 0, sizeof *pad);
	if (!present[chan]) return;
	const KPADStatus* s = &last[chan];
	switch (s->extensionType) {
	case WPAD_EXT_PRO_CONTROLLER: {
		pad->kind = PAD_PRO;
		pad->buttons = s->pro.hold;
		float sticks[4] = {s->pro.leftStick.x, s->pro.leftStick.y, s->pro.rightStick.x, s->pro.rightStick.y};
		memcpy(pad->sticks, sticks, sizeof sticks);
		break;
	}
	case WPAD_EXT_CLASSIC:
	case WPAD_EXT_MPLUS_CLASSIC: {
		pad->kind = PAD_CLASSIC;
		pad->buttons = s->classic.hold;
		float sticks[4] = {s->classic.leftStick.x, s->classic.leftStick.y, s->classic.rightStick.x,
		                   s->classic.rightStick.y};
		memcpy(pad->sticks, sticks, sizeof sticks);
		break;
	}
	default:
		pad->kind = PAD_REMOTE;
		pad->buttons = s->hold;
		if (s->extensionType == WPAD_EXT_NUNCHUK || s->extensionType == WPAD_EXT_MPLUS_NUNCHUK) {
			pad->sticks[0] = s->nunchuk.stick.x;
			pad->sticks[1] = s->nunchuk.stick.y;
		}
	}
}

void ewiiu_input_read(EwiiuInput* in) {
	gamepad(&in->pads[0], &in->touched, in->touch);
	for (int chan = 0; chan < 4; chan++) remote((KPADChan)chan, &in->pads[1 + chan]);
}
