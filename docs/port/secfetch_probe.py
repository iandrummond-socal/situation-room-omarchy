import gi, threading, http.server, json
gi.require_version("Gtk","3.0"); gi.require_version("WebKit2","4.1")
from gi.repository import Gtk, WebKit2, GLib
seen=[]
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self,*a): pass
    def do_GET(self):
        seen.append((self.path,{k:v for k,v in self.headers.items() if k.lower().startswith("sec-fetch")}))
        body=b'<html><body><iframe src="/inner"></iframe></body></html>' if self.path=="/" else b"<html>inner</html>"
        self.send_response(200); self.send_header("Content-Type","text/html"); self.send_header("Content-Length",str(len(body))); self.end_headers(); self.wfile.write(body)
srv=http.server.ThreadingHTTPServer(("127.0.0.1",18899),H); threading.Thread(target=srv.serve_forever,daemon=True).start()
w=Gtk.Window(); v=WebKit2.WebView(); w.add(v); w.set_default_size(300,200); w.show_all(); v.load_uri("http://127.0.0.1:18899/")
def done():
    for p,h in seen: print(p,json.dumps(h))
    Gtk.main_quit(); return False
GLib.timeout_add(4000,done); Gtk.main()
