#include <ghostty_host.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>
#include <errno.h>
#ifdef _WIN32
#include <windows.h>
#include <windowsx.h>
#endif

// The one terminal application of the process, which holds the configuration
// and the fonts. No terminal is in it: those are the session daemon's.
typedef struct {
    ghostty_app_t app;
    // The configuration as loaded, before a theme was folded in.
    ghostty_config_t base_config;
    void *userdata;
} NtermApp;

#ifdef _WIN32
// Holds the window procedure that window_proc replaced.
static const wchar_t window_property[] = L"Nterm.WindowProc";
// An undecorated window has no sizing border. Report a thin band along the
// edges as one so Windows runs its native resize loop, including resize
// cursors and snapping. Maximized windows have no band.
static LRESULT host_resize_hit_test(HWND window, LPARAM lparam) {
    RECT rect;
    if (IsZoomed(window) || !GetWindowRect(window, &rect))
        return HTNOWHERE;
    UINT dpi = GetDpiForWindow(window);
    int band = MulDiv(6, dpi ? (int)dpi : 96, 96);
    int x = GET_X_LPARAM(lparam), y = GET_Y_LPARAM(lparam);
    bool left = x < rect.left + band, right = x >= rect.right - band;
    bool top = y < rect.top + band, bottom = y >= rect.bottom - band;
    if (top) return left ? HTTOPLEFT : right ? HTTOPRIGHT : HTTOP;
    if (bottom) return left ? HTBOTTOMLEFT : right ? HTBOTTOMRIGHT : HTBOTTOM;
    if (left) return HTLEFT;
    if (right) return HTRIGHT;
    return HTNOWHERE;
}
static LRESULT CALLBACK window_proc(HWND window, UINT message, WPARAM wparam, LPARAM lparam) {
    WNDPROC previous = (WNDPROC)GetPropW(window, window_property);
    if (!previous) return DefWindowProcW(window, message, wparam, lparam);
    if (message == WM_NCHITTEST) {
        LRESULT edge = host_resize_hit_test(window, lparam);
        if (edge != HTNOWHERE) return edge;
    }
    // Winit still receives WM_SYSKEYDOWN. Only prevent the default system-menu
    // action generated for Alt+Space, so the app can own this shortcut.
    if (message == WM_SYSCOMMAND && (wparam & 0xfff0) == SC_KEYMENU && lparam == L' ') return 0;
    if (message == WM_NCDESTROY) {
        SetWindowLongPtrW(window, GWLP_WNDPROC, (LONG_PTR)previous);
        RemovePropW(window, window_property);
    }
    return CallWindowProcW(previous, window, message, wparam, lparam);
}
#endif

// Gives a native window its resize edges and Alt+Space handling. These belong
// to the window, not to any terminal in it.
void nterm_window_attach(void *window) {
#ifdef _WIN32
    HWND hwnd = (HWND)window;
    if (!hwnd || GetPropW(hwnd, window_property)) return;
    WNDPROC previous = (WNDPROC)GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
    if (previous && SetPropW(hwnd, window_property, (HANDLE)previous))
        SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)window_proc);
#else
    (void)window;
#endif
}

void nterm_window_detach(void *window) {
#ifdef _WIN32
    HWND hwnd = (HWND)window;
    WNDPROC previous = hwnd ? (WNDPROC)GetPropW(hwnd, window_property) : NULL;
    if (!previous) return;
    if ((WNDPROC)GetWindowLongPtrW(hwnd, GWLP_WNDPROC) == window_proc)
        SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)previous);
    RemovePropW(hwnd, window_property);
#else
    (void)window;
#endif
}

extern void nterm_config_issue(void *userdata, const char *message);
typedef struct {
    uint32_t background, foreground, selection_background, selection_foreground, cursor, cursor_text;
    // Of the last four, those there are.
    uint32_t flags;
    uint32_t palette[256];
} NtermThemeColors;
extern void nterm_theme_colors(void *userdata, const NtermThemeColors *colors, const char *name, size_t name_len);

static uint32_t pack_color(ghostty_config_color_s color) {
    return ((uint32_t)color.r << 16) | ((uint32_t)color.g << 8) | color.b;
}

static void report_theme_colors(ghostty_config_t config, void *userdata) {
    NtermThemeColors colors = {0};
    ghostty_config_color_s color;
    ghostty_config_palette_s palette;
    if (!ghostty_config_get(config, &color, "background", strlen("background"))) return;
    colors.background = pack_color(color);
    if (!ghostty_config_get(config, &color, "foreground", strlen("foreground"))) return;
    colors.foreground = pack_color(color);
    if (!ghostty_config_get(config, &palette, "palette", strlen("palette"))) return;
    for (size_t i = 0; i < 256; ++i) colors.palette[i] = pack_color(palette.colors[i]);
    if (ghostty_config_get(config, &color, "selection-background", strlen("selection-background"))) {
        colors.selection_background = pack_color(color);
        colors.flags |= 1;
    }
    if (ghostty_config_get(config, &color, "selection-foreground", strlen("selection-foreground"))) {
        colors.selection_foreground = pack_color(color);
        colors.flags |= 2;
    }
    if (ghostty_config_get(config, &color, "cursor-color", strlen("cursor-color"))) {
        colors.cursor = pack_color(color);
        colors.flags |= 4;
    }
    if (ghostty_config_get(config, &color, "cursor-text", strlen("cursor-text"))) {
        colors.cursor_text = pack_color(color);
        colors.flags |= 8;
    }
    ghostty_config_theme_name_s name = {0};
    ghostty_config_get(config, &name, "theme", strlen("theme"));
    nterm_theme_colors(userdata, &colors, name.ptr, name.len);
}

// What the application has to be given for its surfaces, of which there are
// none: nothing calls these.
static void wake(void *userdata) { (void)userdata; }
static bool action(ghostty_app_t app, ghostty_target_s target, ghostty_action_s value) {
    (void)app;
    (void)target;
    (void)value;
    return false;
}
static ghostty_clipboard_read_result_e read_clipboard(
    void *userdata,
    ghostty_clipboard_e clipboard,
    void *state,
    const char *const *types,
    size_t count,
    bool confirm
) {
    (void)userdata;
    (void)clipboard;
    (void)state;
    (void)types;
    (void)count;
    (void)confirm;
    return GHOSTTY_CLIPBOARD_READ_UNSUPPORTED;
}
static void confirm_clipboard(
    void *userdata,
    const ghostty_clipboard_confirm_s *value,
    void *state,
    ghostty_clipboard_request_e request
) {
    (void)userdata;
    (void)value;
    (void)state;
    (void)request;
}
static void write_clipboard(
    void *userdata,
    ghostty_clipboard_e clipboard,
    const ghostty_clipboard_content_s *contents,
    size_t count,
    bool confirm
) {
    (void)userdata;
    (void)clipboard;
    (void)contents;
    (void)count;
    (void)confirm;
}
static void close_surface(void *userdata, bool process_alive) {
    (void)userdata;
    (void)process_alive;
}

static void startup_error(char *buffer, size_t capacity, const char *stage, const char *cause) {
    if (buffer && capacity) snprintf(buffer, capacity, "Failed to %s.\n\nNative error: %s", stage,
        cause ? cause : "The native API returned failure without additional details.");
}

// Starts the library, configures it by the arguments, which are all it goes by,
// and makes the application.
// `userdata` is given the theme's colours and each configuration issue,
// here and whenever the settings change.
NtermApp *nterm_app_create(
    size_t argc,
    char **argv,
    void *userdata,
    char *error_buffer,
    size_t error_capacity
) {
    if (error_buffer && error_capacity) error_buffer[0] = '\0';
    if (ghostty_init_utf8(argc, argv) != 0) {
        startup_error(error_buffer, error_capacity, "initialize libghostty", ghostty_last_error());
        return NULL;
    }

    ghostty_clear_error();
    ghostty_config_t config = ghostty_config_new();
    if (!config) {
        startup_error(error_buffer, error_capacity, "allocate the terminal configuration", NULL);
        return NULL;
    }
    ghostty_config_load_cli_args(config);
    // Retain inputs before theme finalization adds theme values to replay.
    ghostty_config_t base_config = ghostty_config_clone(config);
    if (!base_config) {
        startup_error(error_buffer, error_capacity, "clone the terminal configuration", NULL);
        ghostty_config_free(config); return NULL;
    }
    ghostty_config_finalize(config);
    report_theme_colors(config, userdata);
    for (uint32_t i = 0; i < ghostty_config_diagnostics_count(config); ++i) {
        ghostty_diagnostic_s diagnostic = ghostty_config_get_diagnostic(config, i);
        nterm_config_issue(userdata, diagnostic.message);
    }

    NtermApp *app = calloc(1, sizeof(*app));
    if (!app) {
        startup_error(error_buffer, error_capacity, "allocate the terminal application", strerror(errno));
        ghostty_config_free(base_config); ghostty_config_free(config); return NULL;
    }
    ghostty_runtime_config_s runtime = {
        .userdata = NULL,
        .wakeup_cb = wake,
        .action_cb = action,
        .read_clipboard_cb = read_clipboard,
        .confirm_read_clipboard_cb = confirm_clipboard,
        .write_clipboard_cb = write_clipboard,
        .close_surface_cb = close_surface,
    };
    app->app = ghostty_app_new(&runtime, config);
    ghostty_config_free(config);
    if (!app->app) {
        startup_error(error_buffer, error_capacity, "create the embedded terminal application", NULL);
        ghostty_config_free(base_config); free(app); return NULL;
    }
    app->base_config = base_config;
    app->userdata = userdata;
    return app;
}

void nterm_app_destroy(NtermApp *app) {
    if (!app) return;
    ghostty_app_free(app->app);
    ghostty_config_free(app->base_config);
    free(app);
}

// A null `name` keeps the theme; a null `family` and a zero `size` keep the
// font.
bool nterm_app_apply_settings(NtermApp *app, const char *name, const char *family, float size, char *error, size_t capacity) {
    if (!app || !app->base_config) return false;
    ghostty_clear_error();
    ghostty_config_t candidate = ghostty_config_clone(app->base_config);
    if (!candidate) {
        snprintf(error, capacity, "Unable to allocate theme configuration");
        return false;
    }
    bool loaded = (!name || ghostty_config_set_theme(candidate, name)) && ghostty_config_set_font(candidate, family, size);
    // Keep the unfinalized inputs for later theme/font updates.
    ghostty_config_t inputs = loaded ? ghostty_config_clone(candidate) : NULL;
    if (loaded && !inputs) loaded = false;
    if (loaded) ghostty_config_finalize(candidate);
    uint32_t count = ghostty_config_diagnostics_count(candidate);
    if (!loaded || count) {
        snprintf(error, capacity, "%s", count ? ghostty_config_get_diagnostic(candidate, 0).message : "Unable to load theme configuration");
        ghostty_config_free(candidate);
        if (inputs) ghostty_config_free(inputs);
        return false;
    }
    ghostty_app_update_config(app->app, candidate);
    report_theme_colors(candidate, app->userdata);
    ghostty_config_free(app->base_config);
    app->base_config = inputs;
    ghostty_config_free(candidate);
    return true;
}

ghostty_app_t nterm_app_library(NtermApp *app) {
    return app->app;
}

bool nterm_app_cells(NtermApp *app, double scale, ghostty_host_cells_s *result) {
    return ghostty_app_host_cells(app->app, scale, scale, result);
}
