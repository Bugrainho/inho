//! Yer imlerini tarayıcıların ortak HTML biçiminde (Netscape) okur ve yazar.
pub struct Item { pub folder: Option<String>, pub title: String, pub url: String }

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
fn unesc(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

pub fn parse(src: &str) -> Vec<Item> {
    // ASCII küçültme bayt konumlarını korur
    let low = src.to_ascii_lowercase();
    let (mut out, mut stack, mut pending) = (vec![], Vec::<Option<String>>::new(), None::<String>);
    let mut i = 0;
    while let Some(p) = low[i..].find('<') {
        let s = i + p;
        let rest = &low[s..];
        let Some(gt) = rest.find('>') else { break };
        let body = s + gt + 1;
        i = body;
        if rest.starts_with("<h3") {
            let Some(e) = low[body..].find("</h3") else { break };
            pending = Some(unesc(src[body..body + e].trim()));
            i = body + e;
        } else if rest.starts_with("<dl") {
            stack.push(pending.take());
        } else if rest.starts_with("</dl") {
            stack.pop();
        } else if rest.starts_with("<a ") {
            let Some(e) = low[body..].find("</a") else { break };
            i = body + e;
            let tag = &src[s..body];
            let Some(h) = low[s..body].find("href=\"") else { continue };
            let Some(q) = tag[h + 6..].find('"') else { continue };
            let url = unesc(&tag[h + 6..h + 6 + q]);
            if !(url.starts_with("http://") || url.starts_with("https://")) { continue }
            let title = unesc(src[body..body + e].trim());
            let folder = stack.iter().rev().flatten().next().cloned();
            out.push(Item { folder, title: if title.is_empty() { url.clone() } else { title }, url });
        }
    }
    out
}

pub fn write(groups: &[(Option<String>, Vec<(String, String)>)]) -> String {
    let mut o = String::from("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n<TITLE>Bookmarks</TITLE>\n<H1>INHO</H1>\n<DL><p>\n");
    for (f, items) in groups {
        if let Some(f) = f { o += &format!("<DT><H3>{}</H3>\n<DL><p>\n", esc(f)); }
        for (t, u) in items { o += &format!("<DT><A HREF=\"{}\">{}</A>\n", esc(u), esc(t)); }
        if f.is_some() { o += "</DL><p>\n"; }
    }
    o + "</DL><p>\n"
}
