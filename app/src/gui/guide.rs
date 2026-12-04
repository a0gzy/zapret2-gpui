//! The user guide: `docs/GUIDE.md` and its screenshots are built into
//! the program, turned into one styled HTML page and opened in the
//! browser. The same Markdown file reads as is on GitHub.

use std::path::PathBuf;

const GUIDE_MD: &str = include_str!("../../../docs/GUIDE.md");

/// Screenshots the guide refers to as `guide/<name>`.
const IMAGES: &[(&str, &[u8])] = &[
    ("home.png", include_bytes!("../../../docs/guide/home.png")),
    ("strategies.png", include_bytes!("../../../docs/guide/strategies.png")),
    ("tuning.png", include_bytes!("../../../docs/guide/tuning.png")),
    ("configtest.png", include_bytes!("../../../docs/guide/configtest.png")),
    ("groups.png", include_bytes!("../../../docs/guide/groups.png")),
    ("collector.png", include_bytes!("../../../docs/guide/collector.png")),
    ("apps.png", include_bytes!("../../../docs/guide/apps.png")),
    ("network-dns.png", include_bytes!("../../../docs/guide/network-dns.png")),
    ("network-smart.png", include_bytes!("../../../docs/guide/network-smart.png")),
    ("network-hosts.png", include_bytes!("../../../docs/guide/network-hosts.png")),
    ("diagnostics.png", include_bytes!("../../../docs/guide/diagnostics.png")),
    ("logs.png", include_bytes!("../../../docs/guide/logs.png")),
    ("settings-bypass.png", include_bytes!("../../../docs/guide/settings-bypass.png")),
    ("settings-service.png", include_bytes!("../../../docs/guide/settings-service.png")),
    ("settings-app.png", include_bytes!("../../../docs/guide/settings-app.png")),
];

const STYLE: &str = r#"
:root { color-scheme: dark; }
* { box-sizing: border-box; }
html { scroll-padding-top: 24px; }
body { margin: 0; background: #0d1014; color: #d7dde5; font: 16px/1.65 "Segoe UI", system-ui, sans-serif; }
.layout { display: flex; max-width: 1240px; margin: 0 auto; }
nav { position: sticky; top: 0; align-self: flex-start; width: 250px; flex: none; height: 100vh; overflow-y: auto; padding: 28px 12px 28px 24px; border-right: 1px solid #1f262e; }
nav .brand { font-weight: 700; font-size: 18px; color: #fff; margin: 0 0 4px 10px; }
nav .version { color: #6f7b88; font-size: 13px; margin: 0 0 18px 10px; }
nav a { display: block; padding: 7px 10px; border-radius: 8px; color: #a9b4c0; text-decoration: none; font-size: 14.5px; }
nav a:hover { background: #171c22; color: #fff; }
nav a.current { background: rgba(72, 201, 163, .12); color: #fff; font-weight: 600; }
main { flex: 1; min-width: 0; padding: 36px 44px 96px; }
h1 { font-size: 32px; margin: 0 0 12px; color: #fff; }
h2 { font-size: 24px; margin: 56px 0 12px; padding-top: 20px; border-top: 1px solid #1f262e; color: #fff; }
h3 { font-size: 18px; margin: 30px 0 8px; color: #f0f3f6; }
p, li { color: #c3cbd5; }
a { color: #48c9a3; }
strong { color: #f0f3f6; }
code { background: #171c22; border: 1px solid #232b34; border-radius: 6px; padding: 1px 6px; font: 14px Consolas, "Cascadia Mono", monospace; color: #e6ebf0; }
img { display: block; max-width: 100%; margin: 16px 0 20px; border-radius: 12px; border: 1px solid #232b34; box-shadow: 0 12px 40px rgba(0, 0, 0, .45); }
table { border-collapse: collapse; width: 100%; margin: 14px 0; }
th, td { text-align: left; vertical-align: top; padding: 10px 14px; border-bottom: 1px solid #1f262e; }
th { color: #8b97a4; font-weight: 600; font-size: 14px; }
td:first-child { color: #f0f3f6; width: 38%; }
li { margin: 4px 0; }
@media (max-width: 860px) { nav { display: none; } main { padding: 24px 20px 72px; } }
"#;

/// Builds the menu from the page's sections and marks the one in view.
const SCRIPT: &str = r#"
const nav = document.getElementById('toc');
const heads = [...document.querySelectorAll('main h2')];
const links = heads.map(h => {
  const anchor = h.previousElementSibling && h.previousElementSibling.querySelector('a[id]');
  const id = anchor ? anchor.id : '';
  const a = document.createElement('a');
  a.textContent = h.textContent;
  a.href = '#' + id;
  nav.appendChild(a);
  return a;
});
const mark = () => {
  let at = 0;
  heads.forEach((h, i) => { if (h.getBoundingClientRect().top < 140) at = i; });
  links.forEach((a, i) => a.classList.toggle('current', i === at));
};
addEventListener('scroll', mark, { passive: true });
mark();
// Pictures load after the first layout and push the sections down: go
// to the asked section again once everything is in place.
addEventListener('load', () => {
  const target = location.hash && document.getElementById(location.hash.slice(1));
  if (target) target.scrollIntoView();
  mark();
});
"#;

/// The guide as one HTML document.
fn html() -> Result<String, String> {
    let options = markdown::Options {
        parse: markdown::ParseOptions::gfm(),
        compile: markdown::CompileOptions {
            // The file is ours: its `<a id>` anchors must come through.
            allow_dangerous_html: true,
            ..markdown::CompileOptions::gfm()
        },
    };
    let body = markdown::to_html_with_options(GUIDE_MD, &options).map_err(|e| e.to_string())?;
    Ok(format!(
        "<!DOCTYPE html>\n<html lang=\"ru\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>zapret2: справка</title>\n<style>{STYLE}</style>\n</head>\n<body>\n<div class=\"layout\">\n<nav><p class=\"brand\">zapret2</p><p class=\"version\">Справка · версия {}</p><div id=\"toc\"></div></nav>\n<main>\n{body}\n</main>\n</div>\n<script>{SCRIPT}</script>\n</body>\n</html>\n",
        env!("CARGO_PKG_VERSION")
    ))
}

/// Writes the guide next to the settings and opens it in the browser at
/// `section` (an anchor of GUIDE.md; empty = the top).
pub fn open(section: &str) -> Result<(), String> {
    let dir: PathBuf = crate::platform::settings::config_dir().join("guide");
    let images = dir.join("guide");
    std::fs::create_dir_all(&images).map_err(|e| format!("Не удалось создать папку справки: {e}"))?;
    for (name, bytes) in IMAGES {
        let path = images.join(name);
        // Unchanged pictures are left alone: only the size is compared.
        let same = std::fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64);
        if !same {
            std::fs::write(&path, bytes).map_err(|e| format!("Не удалось записать справку: {e}"))?;
        }
    }
    let index = dir.join("index.html");
    std::fs::write(&index, html()?).map_err(|e| format!("Не удалось записать справку: {e}"))?;

    // A file path cannot carry "#section", so a one-line page forwards
    // the browser to the right place.
    let anchor: String = section.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let target = if anchor.is_empty() {
        index
    } else {
        let forward = dir.join("open.html");
        std::fs::write(
            &forward,
            format!("<!DOCTYPE html><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0; url=index.html#{anchor}\"><a href=\"index.html#{anchor}\">Справка zapret2</a>\n"),
        )
        .map_err(|e| format!("Не удалось записать справку: {e}"))?;
        forward
    };
    crate::platform::open_in_shell(&target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_renders_with_every_picture_and_section() {
        let page = html().unwrap();
        // Every picture the text shows is built in, and the other way round.
        for (name, bytes) in IMAGES {
            assert!(bytes.len() > 1000, "{name} is empty");
            assert!(page.contains(&format!("src=\"guide/{name}\"")), "{name} is not used in GUIDE.md");
        }
        let used = page.matches("src=\"guide/").count();
        assert_eq!(used, IMAGES.len(), "GUIDE.md shows a picture that is not built in");
        // The sections the screens open.
        for section in SECTIONS {
            assert!(page.contains(&format!("<a id=\"{section}\"></a>")), "no section {section}");
        }
        assert!(page.contains("<table>"), "tables are not rendered");
    }
}

/// Anchors of GUIDE.md the screens link to (see `Shell::guide_section`).
#[cfg(test)]
const SECTIONS: &[&str] = &[
    "start", "home", "strategies", "tuning", "configtest", "groups", "collector", "lists", "apps", "network",
    "diagnostics", "logs", "settings", "faq",
];

#[cfg(test)]
mod dump {
    /// Manual: writes the page to the folder in GUIDE_OUT for a look.
    #[test]
    #[ignore]
    fn write_guide_page() {
        let dir = std::path::PathBuf::from(std::env::var("GUIDE_OUT").expect("set GUIDE_OUT"));
        std::fs::create_dir_all(dir.join("guide")).unwrap();
        for (name, bytes) in super::IMAGES {
            std::fs::write(dir.join("guide").join(name), bytes).unwrap();
        }
        std::fs::write(dir.join("index.html"), super::html().unwrap()).unwrap();
    }
}
