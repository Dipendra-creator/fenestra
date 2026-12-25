# Fenestra's page viewer: one WebKit view on the server's virtual screen.
# Sign-ins stay in a private folder in the user's home, so the next visit is
# already signed in. It keeps no passwords: WebKitGTK has no password store.
import os, sys
os.environ.setdefault("WEBKIT_DISABLE_COMPOSITING_MODE", "1")
import gi
gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import Gtk, WebKit2, GLib

url, width, height, data, fifo = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4], sys.argv[5]
os.umask(0o077)
os.makedirs(data, mode=0o700, exist_ok=True)
os.chmod(data, 0o700)

def say(*parts):
    line = " ".join(str(p) for p in parts).replace("\n", " ")
    sys.stderr.write("@fen " + line + "\n")
    sys.stderr.flush()

manager = WebKit2.WebsiteDataManager(
    base_data_directory=os.path.join(data, "data"),
    base_cache_directory=os.path.join(data, "cache"),
)
context = WebKit2.WebContext.new_with_website_data_manager(manager)
context.get_cookie_manager().set_persistent_storage(
    os.path.join(data, "cookies.sqlite"), WebKit2.CookiePersistentStorage.SQLITE
)
view = WebKit2.WebView.new_with_context(context)
settings = view.get_settings()
settings.set_enable_developer_extras(False)
settings.set_javascript_can_open_windows_automatically(False)

window = Gtk.Window(title="Page")
window.set_decorated(False)
window.set_default_size(width, height)
window.move(0, 0)
window.add(view)
window.connect("destroy", Gtk.main_quit)
window.show_all()

LOCAL = ("127.0.0.1", "localhost", "::1", "[::1]")

def host_of(uri):
    try:
        return GLib.Uri.parse(uri, GLib.UriFlags.NONE).get_host() or ""
    except Exception:
        return ""

def on_title(v, _p):
    title = v.get_title() or ""
    window.set_title(title or "Page")
    say("title", title)
view.connect("notify::title", on_title)
view.connect("notify::uri", lambda v, _p: say("url", v.get_uri() or ""))
view.connect("notify::estimated-load-progress",
             lambda v, _p: say("progress", int(v.get_estimated_load_progress() * 100)))

def on_create(v, action):
    # Links that open a new window open here instead.
    v.load_request(action.get_request())
    return None
view.connect("create", on_create)

def on_tls(v, failing_uri, certificate, errors):
    # Only this server's own addresses may use a certificate the browser
    # can't check, as panels on a local port often do.
    host = host_of(failing_uri)
    if host in LOCAL:
        context.allow_tls_certificate_for_host(certificate, host)
        v.load_uri(failing_uri)
        return True
    return False
view.connect("load-failed-with-tls-errors", on_tls)

def on_download(_ctx, download):
    say("download", download.get_request().get_uri() if download.get_request() else "")
    download.cancel()
context.connect("download-started", on_download)

fd = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)
pending = b""
def on_command(_src, _cond):
    global pending
    try:
        pending += os.read(fd, 65536)
    except BlockingIOError:
        return True
    while b"\n" in pending:
        raw, pending = pending.split(b"\n", 1)
        line = raw.decode("utf-8", "replace")
        cmd, _, arg = line.partition(" ")
        if cmd == "nav" and arg:
            view.load_uri(arg)
        elif cmd == "back":
            view.go_back()
        elif cmd == "forward":
            view.go_forward()
        elif cmd == "reload":
            view.reload()
        elif cmd == "stop":
            view.stop_loading()
        elif cmd == "zoom" and arg:
            try:
                view.set_zoom_level(max(0.3, min(3.0, float(arg))))
            except ValueError:
                pass
    return True
GLib.io_add_watch(fd, GLib.IO_IN, on_command)

view.load_uri(url)
Gtk.main()
