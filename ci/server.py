"""Simülatör denemesi için küçük site: gelen çerezleri kaydeder, dosya indirir."""
import http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(s):
        p = s.path.split('?')[0]
        if p == '/favicon.ico': return s.send_error(404)
        open('shots/istekler.txt', 'a').write(f"{p} [{s.headers.get('Cookie', '')}]\n")
        b = b'INHO' * 50000 if p == '/dosya' else f'<meta name=viewport content="width=device-width"><title>Deneme {p}</title><h1>{p}</h1><p>Gelen cerez: {s.headers.get("Cookie", "yok")}</p>'.encode()
        s.send_response(200)
        if p == '/normal': s.send_header('Set-Cookie', 'kim=normal; Max-Age=9999')
        if p == '/gizli1': s.send_header('Set-Cookie', 'kim=gizli; Max-Age=9999')
        if p == '/dosya': s.send_header('Content-Disposition', 'attachment; filename="../deneme dosyasi.pdf"')
        s.send_header('Content-Type', 'application/pdf' if p == '/dosya' else 'text/html; charset=utf-8')
        s.send_header('Content-Length', str(len(b))); s.end_headers(); s.wfile.write(b)
    def log_message(s, *a): pass
http.server.ThreadingHTTPServer(('127.0.0.1', 8123), H).serve_forever()
