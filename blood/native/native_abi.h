#pragma once
#include <stdint.h>

#define NATIVE_LOOK_KNOWN     (1ull << 0)
#define NATIVE_LOOK_DARK      (1ull << 1)
#define NATIVE_LOOK_CONTRAST  (1ull << 2)
#define NATIVE_LOOK_ACCENT    (1ull << 3)
#define NATIVE_LOOK_RGB_SHIFT 32

#define NATIVE_WINDOW_MAXIMIZED   (1ull << 0)
#define NATIVE_WINDOW_FULL_SCREEN (1ull << 1)

#define NATIVE_ITEM_DISABLED (1 << 0)
#define NATIVE_ITEM_CHECKED  (1 << 1)

int32_t  blood_native_start(void);
uint64_t blood_native_next(uint8_t *out, uint64_t cap);
uint64_t blood_native_look(void);
uint64_t blood_native_set_menus(const uint8_t *text, uint64_t len);
uint64_t blood_native_menu_titles(uint8_t *out, uint64_t cap);
uint64_t blood_native_choose(const uint8_t *id, uint64_t len);
uint64_t blood_native_window_state(uint64_t host);
void     blood_native_maximize(uint64_t host);
void     blood_native_keep_visible(uint64_t host);
int64_t  blood_native_trash(const uint8_t *path, uint64_t len, uint8_t *out, uint64_t cap);
void     blood_native_click(uint64_t host, uint32_t button, float x, float y);
