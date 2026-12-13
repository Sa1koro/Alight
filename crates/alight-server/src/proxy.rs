//! Which proxy an outgoing request (map tiles) goes through.
//!
//! "Follow the system" needs more than ureq does on its own: ureq reads the Windows proxy
//! setting once per agent and only understands the plain `host:port` form. Proxy tools often
//! write the per-protocol form (`http=127.0.0.1:10809;https=...;socks=...`) and are switched
//! on and off while Alight runs, so the Windows setting is read here and re-read every few
//! seconds. Proxy environment variables keep ureq's own handling (including `NO_PROXY`).

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How to reach a URL under the user's proxy setting.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Route {
    /// ureq's handling of `ALL_PROXY` / `HTTPS_PROXY` / `HTTP_PROXY` and `NO_PROXY`.
    Env,
    Direct,
    /// A proxy URL that `ureq::Proxy::new` understands.
    Proxy(String),
}

/// `setting` is the stored value: "" follows the system, "direct" uses no proxy, anything
/// else is a proxy address.
pub fn route(setting: &str, url: &str) -> Route {
    match setting.trim() {
        "" => system_route(url),
        "direct" => Route::Direct,
        p => Route::Proxy(normalize(p)),
    }
}

/// SOCKS5 with the proxy resolving host names, as browsers do: behind a filtering network the
/// local resolver may not return a tile server's real address.
pub fn normalize(p: &str) -> String {
    let p = p.trim();
    for scheme in ["socks5://", "socks://"] {
        if p.get(..scheme.len()).is_some_and(|h| h.eq_ignore_ascii_case(scheme)) {
            return format!("socks5h://{}", &p[scheme.len()..]);
        }
    }
    p.to_string()
}

const ENV_VARS: &[&str] = &[
    "ALL_PROXY",
    "all_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
];

fn env_proxy_set() -> bool {
    ENV_VARS
        .iter()
        .any(|v| std::env::var(v).is_ok_and(|s| !s.trim().is_empty()))
}

fn system_route(url: &str) -> Route {
    if env_proxy_set() {
        return Route::Env;
    }
    let (https, host) = split_url(url);
    let w = windows_setting();
    match parse_windows_proxy(&w.server, https) {
        Some(p) if !bypassed(&w.bypass, &host) => Route::Proxy(normalize(&p)),
        _ => Route::Direct,
    }
}

/// (is https, lower-case host without port) of an absolute URL.
fn split_url(url: &str) -> (bool, String) {
    let (scheme, rest) = url.split_once("://").unwrap_or(("https", url));
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match hostport.strip_prefix('[') {
        // [IPv6]:port
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => hostport.rsplit_once(':').map_or(hostport, |(h, _)| h),
    };
    (!scheme.eq_ignore_ascii_case("http"), host.to_ascii_lowercase())
}

/// The proxy URL for a request from the value of Windows' `ProxyServer` setting: either one
/// `host:port` for everything, or `http=host:port;https=host:port;socks=host:port`.
/// Like Windows, an HTTPS request uses the `https` entry (an ordinary HTTP proxy asked to
/// tunnel), then `socks`; no entry for the protocol means a direct connection.
pub fn parse_windows_proxy(value: &str, https: bool) -> Option<String> {
    let with_scheme = |v: &str, default: &str| -> Option<String> {
        let v = v.trim().trim_end_matches('/');
        if v.is_empty() {
            return None;
        }
        Some(if v.contains("://") {
            v.to_string()
        } else {
            format!("{default}://{v}")
        })
    };
    let value = value.trim();
    if !value.contains('=') {
        return with_scheme(value.split([';', ' ']).next()?, "http");
    }
    let (mut http, mut tls, mut socks) = (None, None, None);
    for part in value.split([';', ' ']) {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        match k.trim().to_ascii_lowercase().as_str() {
            "http" => http = with_scheme(v, "http"),
            "https" => tls = with_scheme(v, "http"),
            "socks" => socks = with_scheme(v, "socks5h"),
            _ => {}
        }
    }
    if https { tls } else { http }.or(socks)
}

/// Windows' `ProxyOverride` list (`localhost;127.*;192.168.*;<local>`) says not to use the proxy
/// for this host. Loopback addresses never go through a proxy here.
pub fn bypassed(overrides: &str, host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    if host == "localhost" || host == "::1" || host.starts_with("127.") {
        return true;
    }
    overrides
        .split([';', ' '])
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .any(|e| match e.as_str() {
            // Names without a dot: machines on the local network.
            "<local>" => !host.contains('.') && !host.contains(':'),
            pattern => glob(pattern.as_bytes(), host.as_bytes()),
        })
}

/// `*` matches any run of characters.
fn glob(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some((b'*', rest)) => (0..=text.len()).any(|i| glob(rest, &text[i..])),
        Some((c, rest)) => text.split_first().is_some_and(|(t, more)| t == c && glob(rest, more)),
    }
}

#[derive(Debug, Clone, Default)]
struct WinProxy {
    /// `ProxyServer` while the proxy is switched on, else empty.
    server: String,
    bypass: String,
    /// A proxy auto-config script is set (not supported here).
    pac: bool,
}

#[cfg(windows)]
fn read_windows() -> WinProxy {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
    let Ok(k) = winreg::RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings", KEY_READ)
    else {
        return WinProxy::default();
    };
    let enabled = k.get_value::<u32, _>("ProxyEnable").is_ok_and(|v| v == 1);
    WinProxy {
        server: match enabled {
            true => k.get_value::<String, _>("ProxyServer").unwrap_or_default(),
            false => String::new(),
        },
        bypass: k.get_value::<String, _>("ProxyOverride").unwrap_or_default(),
        pac: k
            .get_value::<String, _>("AutoConfigURL")
            .is_ok_and(|s| !s.trim().is_empty()),
    }
}

#[cfg(not(windows))]
fn read_windows() -> WinProxy {
    WinProxy::default()
}

fn windows_setting() -> WinProxy {
    static CACHE: Mutex<Option<(Instant, WinProxy)>> = Mutex::new(None);
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    match &*g {
        Some((at, w)) if at.elapsed() < Duration::from_secs(3) => w.clone(),
        _ => {
            let w = read_windows();
            *g = Some((Instant::now(), w.clone()));
            w
        }
    }
}

/// `host:port` (with the scheme for SOCKS) of a proxy URL, without any user name or password.
fn display(proxy_url: &str) -> Option<String> {
    let p = ureq::Proxy::new(proxy_url).ok()?;
    let hp = format!("{}:{}", p.host(), p.port());
    Some(match proxy_url.to_ascii_lowercase().starts_with("socks") {
        true => format!("socks5://{hp}"),
        false => hp,
    })
}

/// What "follow the system" means right now, for the settings page: the proxy in use for
/// HTTPS (None = direct) and a hint when the system has a proxy setup Alight cannot use.
pub fn system_info() -> (Option<String>, Option<&'static str>) {
    if env_proxy_set() {
        let p = ureq::Proxy::try_from_env().map(|p| format!("{}:{}", p.host(), p.port()));
        return (p, None);
    }
    let w = windows_setting();
    match parse_windows_proxy(&w.server, true) {
        Some(p) => (display(&normalize(&p)), None),
        None if !w.server.trim().is_empty() => (
            None,
            Some("系统代理里没有给 HTTPS 设置代理，地图会直接连接；可以在这里手动填写代理地址"),
        ),
        None if w.pac => (
            None,
            Some("系统用的是自动配置脚本（PAC），栖光读不了它；请在这里手动填写代理地址"),
        ),
        None => (None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_proxy_forms() {
        let p = parse_windows_proxy;
        assert_eq!(p("127.0.0.1:10809", true).as_deref(), Some("http://127.0.0.1:10809"));
        assert_eq!(p(" 127.0.0.1:10809 ", false).as_deref(), Some("http://127.0.0.1:10809"));
        assert_eq!(
            p("http://proxy.lan:8080/", true).as_deref(),
            Some("http://proxy.lan:8080")
        );
        let per = "http=127.0.0.1:10809;https=127.0.0.1:10810;socks=127.0.0.1:10808";
        assert_eq!(p(per, true).as_deref(), Some("http://127.0.0.1:10810"));
        assert_eq!(p(per, false).as_deref(), Some("http://127.0.0.1:10809"));
        assert_eq!(
            p("socks=127.0.0.1:10808", true).as_deref(),
            Some("socks5h://127.0.0.1:10808")
        );
        assert_eq!(
            p("HTTP=a:1 ; SOCKS=b:2", true).as_deref(),
            Some("socks5h://b:2"),
            "no https entry"
        );
        assert_eq!(p("http=a:1", true), None, "Windows connects directly for https then");
        assert_eq!(p("ftp=a:1", false), None);
        assert_eq!(p("", true), None);
        assert_eq!(p("https=", true), None);
        // Every result is something ureq accepts.
        for v in ["127.0.0.1:10809", per, "socks=127.0.0.1:10808"] {
            assert!(ureq::Proxy::new(&p(v, true).unwrap()).is_ok(), "{v}");
        }
    }

    #[test]
    fn bypass_list() {
        let list = "localhost;127.*;10.*;192.168.*;*.corp.example;<local>";
        assert!(bypassed(list, "192.168.1.20"));
        assert!(bypassed(list, "nas"));
        assert!(bypassed(list, "Tiles.Corp.Example"));
        assert!(!bypassed(list, "tile.openstreetmap.org"));
        assert!(!bypassed(list, "172.16.0.1"));
        assert!(bypassed("", "localhost") && bypassed("", "127.0.0.1") && bypassed("", "::1"));
        assert!(!bypassed("", "nas"));
        assert!(glob(b"a*c*", b"abcabc") && !glob(b"a*c", b"abcab"));
    }

    #[test]
    fn urls_and_settings() {
        assert_eq!(
            split_url("https://Tile.Example.org/1/2/3.png"),
            (true, "tile.example.org".into())
        );
        assert_eq!(split_url("http://u:p@nas:8080/x"), (false, "nas".into()));
        assert_eq!(split_url("http://[::1]:8080/x"), (false, "::1".into()));
        assert_eq!(normalize("socks5://127.0.0.1:1080"), "socks5h://127.0.0.1:1080");
        assert_eq!(normalize("SOCKS://h:1"), "socks5h://h:1");
        assert_eq!(normalize("socks5h://h:1"), "socks5h://h:1");
        assert_eq!(normalize("socks4://h:1"), "socks4://h:1");
        assert_eq!(normalize(" http://h:1 "), "http://h:1");
        assert_eq!(route("direct", "https://a.example/"), Route::Direct);
        assert_eq!(
            route("socks5://127.0.0.1:1080", "https://a.example/"),
            Route::Proxy("socks5h://127.0.0.1:1080".into())
        );
        assert_eq!(
            display("http://user:secret@10.0.0.2:3128").as_deref(),
            Some("10.0.0.2:3128")
        );
        assert_eq!(
            display("socks5h://127.0.0.1:1080").as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
    }
}
