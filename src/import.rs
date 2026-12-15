//! Импорт паролей из CSV-экспорта Firefox.
//! Формат: шапка `"url","username","password",...`, дальше строки в кавычках.

pub struct Imported {
    pub site: String,
    pub login: String,
    pub password: String,
}

/// Разбирает CSV по правилам RFC 4180: кавычки, запятые и переводы строк
/// внутри полей.
fn rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                other => field.push(other),
            }
        } else {
            match c {
                '"' => quoted = true,
                ',' => row.push(std::mem::take(&mut field)),
                '\r' | '\n' => {
                    if c == '\r' && chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                other => field.push(other),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Оставляет только настоящие сайты: `chrome://`, `moz-extension://` и
/// служебные записи Firefox-аккаунта отбрасываются.
pub fn parse_firefox_csv(text: &str) -> Vec<Imported> {
    // UTF-8 BOM в начале файла не должен прятать первый заголовок
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rows = rows(text);
    let Some(header) = rows.first() else {
        return Vec::new();
    };
    let find = |name: &str| {
        header
            .iter()
            .position(|cell| cell.trim().eq_ignore_ascii_case(name))
    };
    let (Some(url_i), Some(login_i), Some(password_i)) =
        (find("url"), find("username"), find("password"))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in &rows[1..] {
        let (Some(url), Some(login), Some(password)) =
            (row.get(url_i), row.get(login_i), row.get(password_i))
        else {
            continue;
        };
        if password.is_empty() {
            continue;
        }
        let Ok(parsed) = url::Url::parse(url) else {
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            continue;
        }
        let Some(host) = parsed.host_str().filter(|host| !host.is_empty()) else {
            continue;
        };
        out.push(Imported {
            site: host.to_string(),
            login: login.clone(),
            password: password.clone(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_firefox_export() {
        let csv = concat!(
            "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\"\r\n",
            "\"https://example.com/login\",\"user@example.com\",\"pa,ss\"\"word\",\"\",\"https://example.com\",\"g1\"\r\n",
            "\"chrome://FirefoxAccounts\",\"account\",\"secret\",\"\",\"\",\"g2\"\r\n",
            "\"http://plain.example\",\"plain\",\"pass2\",\"\",\"\",\"g3\"\r\n",
            "\"https://empty.example\",\"nobody\",\"\",\"\",\"\",\"g4\"\r\n",
        );
        let parsed = parse_firefox_csv(csv);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].site, "example.com");
        assert_eq!(parsed[0].login, "user@example.com");
        assert_eq!(parsed[0].password, "pa,ss\"word");
        assert_eq!(parsed[1].site, "plain.example");
    }

    #[test]
    fn ignores_unknown_header() {
        assert!(parse_firefox_csv("a,b,c\n1,2,3\n").is_empty());
    }

    #[test]
    fn accepts_bom_before_header() {
        let csv = "\u{feff}\"url\",\"username\",\"password\"\r\n\"https://example.com\",\"u\",\"p\"\r\n";
        let parsed = parse_firefox_csv(csv);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].site, "example.com");
    }
}
