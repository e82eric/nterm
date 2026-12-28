// What a window of its own drawing is to Windows besides a rectangle.
#include <stdbool.h>
#include <stddef.h>
#ifdef _WIN32
#include <windows.h>
#include <windowsx.h>
#endif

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
