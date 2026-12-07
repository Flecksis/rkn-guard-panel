use anyhow::{Result, ensure};
use std::collections::BTreeMap;

pub type Catalog = BTreeMap<(bool, String), bool>;

pub fn valid_rule(value: &str) -> bool {
    if value.len() > 4096 {
        return false;
    }
    let mut fields = value.split_whitespace();
    let Some(target) = fields.next() else {
        return false;
    };
    let asn = target
        .get(..2)
        .is_some_and(|p| p.eq_ignore_ascii_case("as"))
        && target[2..].bytes().all(|c| c.is_ascii_digit())
        && target[2..]
            .parse::<u32>()
            .is_ok_and(|n| n > 0 && n < u32::MAX);
    let valid_ip = |value: &str| {
        value
            .parse::<std::net::IpAddr>()
            .ok()
            .filter(|ip| !matches!(ip, std::net::IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some()))
    };
    let network = target.split_once('/').is_some_and(|(ip, bits)| {
        valid_ip(ip).is_some_and(|ip| {
            bits.bytes().all(|c| c.is_ascii_digit())
                && bits
                    .parse::<u8>()
                    .is_ok_and(|n| n > 0 && n <= if ip.is_ipv4() { 32 } else { 128 })
        })
    });
    if !(asn || network || valid_ip(target).is_some()) {
        return false;
    }
    let Some(protocol) = fields.next() else {
        return true;
    };
    let Some(ports) = fields.next() else {
        return false;
    };
    let port = |p: &str| {
        p.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| p.parse::<u16>().ok().filter(|n| *n > 0))
            .flatten()
    };
    matches!(protocol, "tcp" | "udp")
        && fields.next().is_none()
        && ports.split(',').all(|part| {
            let (first, last) = part.split_once('-').unwrap_or((part, part));
            port(first).zip(port(last)).is_some_and(|(lo, hi)| lo <= hi)
        })
}

pub fn rules(output: &str, exception: bool) -> Result<Catalog> {
    let mut rows = Catalog::new();
    if output.trim()
        == if exception {
            "Исключений нет."
        } else {
            "Ручных банов нет."
        }
    {
        return Ok(rows);
    }
    for line in output.lines().filter(|s| !s.trim().is_empty()) {
        let value = if exception {
            ensure!(valid_rule(line), "Некорректное исключение");
            line.split_whitespace().collect::<Vec<_>>().join(" ")
        } else {
            line.trim().parse::<std::net::IpAddr>()?.to_string()
        };
        rows.insert((exception, value), true);
    }
    ensure!(!rows.is_empty(), "Сервер не вернул список правил");
    Ok(rows)
}

// Форматы команд list и base-list уже доступны на серверах с управлением из панели.
pub fn parse(output: &str, base: bool) -> Result<Catalog> {
    let mut rows = Catalog::new();
    let mut lines = output.lines();
    let mut empty = false;
    let mut expected = None;
    while let Some(line) = lines.next() {
        let line = line.trim();
        ensure!(
            line != "Показан конец вывода.",
            "Сервер вернул неполный список"
        );
        if let Some(summary) = line.strip_prefix("Всего: ") {
            expected = Some(
                summary
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .parse::<usize>()?,
            );
        }
        empty |= line == "Базовые списки не заданы."
            || line == "Дополнительные списки пока не добавлены.";
        let Some((number, status)) = line.split_once(". ● ") else {
            continue;
        };
        number.parse::<usize>()?;
        let enabled = match status.to_lowercase().as_str() {
            "включён" => true,
            "выключен" | "отключён" => false,
            _ => anyhow::bail!("Неизвестное состояние списка"),
        };
        let url = lines.next().unwrap_or("").trim();
        ensure!(
            url.starts_with("https://") || url.starts_with("http://"),
            "Нет адреса источника"
        );
        ensure!(
            rows.insert((base, url.into()), enabled).is_none(),
            "Источник повторяется"
        );
    }
    ensure!(
        !rows.is_empty() || empty,
        "Сервер не вернул каталог списков"
    );
    ensure!(
        expected.is_none_or(|n| n == rows.len()),
        "Сервер вернул неполный список"
    );
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ручные_баны_и_исключения() {
        assert!(
            rules("2001:db8::1", false)
                .unwrap()
                .contains_key(&(false, "2001:db8::1".into()))
        );
        assert_eq!(
            rules("192.0.2.1 tcp 80\n192.0.2.1 udp 80", true)
                .unwrap()
                .len(),
            2
        );
        assert!(rules("Исключений нет.", true).unwrap().is_empty());
        assert!(rules("Показан конец вывода.\n192.0.2.1", false).is_err());
    }
    #[test]
    fn расширенные_правила() {
        for rule in [
            "192.0.2.0/24 tcp 80,443-500",
            "2001:db8::/32",
            "AS3333 udp 53",
        ] {
            assert!(
                rules(rule, true)
                    .unwrap()
                    .contains_key(&(true, rule.into()))
            );
        }
        for rule in [
            "AS0",
            "::/0",
            "192.0.2.1 tcp 500-443",
            "AS3333 udp 53,",
            "--help",
        ] {
            assert!(!valid_rule(rule), "{rule}");
        }
    }
    #[test]
    fn состояния_списков() {
        let url = "https://example.org/list";
        let base = parse(&format!("1. ● Отключён\n   {url}\n"), true).unwrap();
        let extra = parse(
            &format!("Всего: 1 · Включено: 1\n\n7. ● включён\n   {url}\n   Подсетей в копии: 2\n"),
            false,
        )
        .unwrap();
        assert_eq!(base[&(true, url.into())], false);
        assert!(extra[&(false, url.into())]);
        assert!(
            parse(
                "Всего: 0 · Включено: 0\nДополнительные списки пока не добавлены.",
                false
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            parse(
                "Показан конец вывода.\n1. ● включён\nhttps://example.org",
                false
            )
            .is_err()
        );
    }
}
