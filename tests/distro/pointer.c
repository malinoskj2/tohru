/* Keeps a wlr virtual pointer alive for the whole session, so a headless seat has a
 * pointer before the shell starts, and clicks where stdin says:
 *   move X Y | click X Y | quit
 * Usage: pointer WIDTH HEIGHT. Prints "ready" once the device exists, then one line per command. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wayland-client.h>
#include "virtual-pointer.h"

static struct zwlr_virtual_pointer_manager_v1 *manager;

static void global(void *data, struct wl_registry *registry, uint32_t name,
                   const char *interface, uint32_t version) {
    (void)data;
    (void)version;
    if (strcmp(interface, "zwlr_virtual_pointer_manager_v1") == 0)
        manager = wl_registry_bind(registry, name, &zwlr_virtual_pointer_manager_v1_interface, 1);
}

static void removed(void *data, struct wl_registry *registry, uint32_t name) {
    (void)data;
    (void)registry;
    (void)name;
}

static const struct wl_registry_listener listener = {global, removed};

static int button(struct wl_display *display, struct zwlr_virtual_pointer_v1 *pointer, uint32_t state) {
    zwlr_virtual_pointer_v1_button(pointer, 0, 0x110, state);
    zwlr_virtual_pointer_v1_frame(pointer);
    return wl_display_roundtrip(display) < 0;
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    unsigned int width = (unsigned int)atoi(argv[1]), height = (unsigned int)atoi(argv[2]);
    struct wl_display *display = wl_display_connect(NULL);
    if (!display) return 3;
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &listener, NULL);
    if (wl_display_roundtrip(display) < 0 || !manager) return 4;
    struct zwlr_virtual_pointer_v1 *pointer =
        zwlr_virtual_pointer_manager_v1_create_virtual_pointer(manager, NULL);
    zwlr_virtual_pointer_v1_motion_absolute(pointer, 0, width / 2, height / 2, width, height);
    zwlr_virtual_pointer_v1_frame(pointer);
    if (wl_display_roundtrip(display) < 0) return 5;
    puts("ready");
    fflush(stdout);
    char command[128];
    while (fgets(command, sizeof(command), stdin)) {
        unsigned int x, y;
        char verb[16];
        if (strcmp(command, "quit\n") == 0) break;
        if (sscanf(command, "%15s %u %u", verb, &x, &y) != 3 || x >= width || y >= height) return 6;
        zwlr_virtual_pointer_v1_motion_absolute(pointer, 0, x, y, width, height);
        zwlr_virtual_pointer_v1_frame(pointer);
        if (wl_display_roundtrip(display) < 0) return 7;
        if (strcmp(verb, "click") == 0 &&
            (button(display, pointer, WL_POINTER_BUTTON_STATE_PRESSED) ||
             button(display, pointer, WL_POINTER_BUTTON_STATE_RELEASED)))
            return 8;
        printf("%s %u %u\n", verb, x, y);
        fflush(stdout);
    }
    zwlr_virtual_pointer_v1_destroy(pointer);
    wl_display_disconnect(display);
    return 0;
}
