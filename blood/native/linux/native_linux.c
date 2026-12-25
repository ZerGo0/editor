#include "native_abi.h"

int32_t blood_native_start(void) { return -1; }

uint64_t blood_native_next(uint8_t *out, uint64_t cap) {
    (void)out; (void)cap;
    return 0;
}

uint64_t blood_native_look(void) { return 0; }

uint64_t blood_native_set_menus(const uint8_t *text, uint64_t len) {
    (void)text; (void)len;
    return 0;
}

uint64_t blood_native_menu_titles(uint8_t *out, uint64_t cap) {
    (void)out; (void)cap;
    return 0;
}

uint64_t blood_native_choose(const uint8_t *id, uint64_t len) {
    (void)id; (void)len;
    return 0;
}

int64_t blood_native_trash(const uint8_t *path, uint64_t len, uint8_t *out, uint64_t cap) {
    (void)path; (void)len; (void)out; (void)cap;
    return 0;
}
