//! Adres çubuğuna yazılan metnin adres mi arama mı olduğuna karar verir.
use url::Url;

pub fn engine_url(engine: &str, q: &str) -> String {
    let base = match engine {
        "bing" => "https://www.bing.com/search",
        "duckduckgo" => "https://duckduckgo.com/",
        _ => "https://www.google.com/search",
    };
    Url::parse_with_params(base, &[("q", q)]).unwrap().into()
}

pub fn resolve(input: &str, engine: &str) -> Option<String> {
    let t = input.trim();
    if t.is_empty() {
        return None;
    }
    Some(as_url(t).unwrap_or_else(|| engine_url(engine, t)))
}

pub fn as_url(t: &str) -> Option<String> {
    if t.chars().any(char::is_whitespace) {
        return None;
    }
    let low = t.to_ascii_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") {
        let u = Url::parse(t).ok()?;
        return u.host_str().filter(|h| !h.is_empty()).map(|_| u.to_string());
    }
    // javascript:, data:, file: gibi şemalar asla adres sayılmaz
    if t.contains("://") || t.starts_with(['.', '/', '?', '#']) || t.contains('@') {
        return None;
    }
    let authority = t.split(['/', '?', '#']).next()?;
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
        Some(_) => return None,
        None => (authority, None),
    };
    let is_ip = host.parse::<std::net::Ipv4Addr>().is_ok();
    let local = host.eq_ignore_ascii_case("localhost");
    if is_ip || local {
        return Url::parse(&format!("http://{t}")).ok().map(Into::into);
    }
    let labels: Vec<&str> = host.split('.').collect();
    let tld = labels.last()?;
    let ok = labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty() && !l.starts_with('-') && l.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        })
        && tld.chars().count() >= 2
        && (tld.starts_with("xn--") || tld.chars().all(char::is_alphabetic));
    if !ok {
        return None;
    }
    let _ = port;
    Url::parse(&format!("https://{t}")).ok().map(Into::into)
}

/// Aramalarda Türkçe harf ve büyük/küçük farkını yok sayar.
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| *c != '\u{307}')
        .map(|c| match c {
            'ı' => 'i', 'ş' => 's', 'ğ' => 'g', 'ç' => 'c', 'ö' => 'o', 'ü' => 'u',
            'â' => 'a', 'î' => 'i', 'û' => 'u', c => c,
        })
        .collect()
}

pub fn host(url: &str) -> String {
    Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string())).unwrap_or_default()
}
