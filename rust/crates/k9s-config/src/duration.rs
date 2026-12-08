//! `time.ParseDuration` et `time.Duration.String` de Go, pour `apiServerTimeout`.

/// Durée Go en nanosecondes.
pub type Nanos = i64;

/// Une seconde en nanosecondes.
pub const SECOND: Nanos = 1_000_000_000;

/// `client.DefaultCallTimeoutDuration` : 120 s.
pub const DEFAULT_CALL_TIMEOUT: Nanos = 120 * SECOND;

fn unit(u: &str) -> Option<u64> {
    Some(match u {
        "ns" => 1,
        "us" | "µs" | "μs" => 1_000,
        "ms" => 1_000_000,
        "s" => 1_000_000_000,
        "m" => 60_000_000_000,
        "h" => 3_600_000_000_000,
        _ => return None,
    })
}

/// `time.ParseDuration`.
///
/// # Errors
/// Le message de Go (`time: invalid duration "x"`, unité inconnue, dépassement).
pub fn parse(s: &str) -> Result<Nanos, String> {
    let quoted = format!("{s:?}");
    let invalid = || format!("time: invalid duration {quoted}");
    let mut rest = s;
    let neg = rest.starts_with('-');
    if neg || rest.starts_with('+') {
        rest = &rest[1..];
    }
    if rest == "0" {
        return Ok(0);
    }
    if rest.is_empty() {
        return Err(invalid());
    }
    let mut total: u64 = 0;
    while !rest.is_empty() {
        let b = rest.as_bytes()[0];
        if !(b == b'.' || b.is_ascii_digit()) {
            return Err(invalid());
        }
        let int_len = rest.bytes().take_while(u8::is_ascii_digit).count();
        let pre = int_len > 0;
        let mut v: u64 = 0;
        for c in rest[..int_len].bytes() {
            v = v
                .checked_mul(10)
                .and_then(|v| v.checked_add(u64::from(c - b'0')))
                .ok_or_else(invalid)?;
        }
        rest = &rest[int_len..];
        let mut frac: u64 = 0;
        let mut scale: f64 = 1.0;
        let mut post = false;
        if let Some(r) = rest.strip_prefix('.') {
            rest = r;
            let n = rest.bytes().take_while(u8::is_ascii_digit).count();
            post = n > 0;
            let mut overflow = false;
            for c in rest[..n].bytes() {
                if overflow {
                    continue;
                }
                match frac
                    .checked_mul(10)
                    .and_then(|f| f.checked_add(u64::from(c - b'0')))
                {
                    Some(f) => {
                        frac = f;
                        scale *= 10.0;
                    }
                    None => overflow = true,
                }
            }
            rest = &rest[n..];
        }
        if !pre && !post {
            return Err(invalid());
        }
        let ulen = rest
            .char_indices()
            .find(|(_, c)| *c == '.' || c.is_ascii_digit())
            .map_or(rest.len(), |(i, _)| i);
        if ulen == 0 {
            return Err(format!("time: missing unit in duration {quoted}"));
        }
        let u = &rest[..ulen];
        let Some(unit) = unit(u) else {
            return Err(format!("time: unknown unit {u:?} in duration {quoted}"));
        };
        rest = &rest[ulen..];
        v = v.checked_mul(unit).ok_or_else(invalid)?;
        if frac > 0 {
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss
            )]
            let f = (frac as f64 * (unit as f64 / scale)) as u64;
            v = v.checked_add(f).ok_or_else(invalid)?;
        }
        total = total.checked_add(v).ok_or_else(invalid)?;
        if total > 1 << 63 {
            return Err(invalid());
        }
    }
    if neg {
        return Ok(0_i64.wrapping_sub_unsigned(total));
    }
    i64::try_from(total).map_err(|_| invalid())
}

fn fmt_frac(buf: &mut Vec<u8>, mut v: u64, prec: usize) -> u64 {
    let mut print = false;
    let mut digits = Vec::new();
    for _ in 0..prec {
        let digit = v % 10;
        print = print || digit != 0;
        if print {
            digits.push(b'0' + u8::try_from(digit).unwrap_or(0));
        }
        v /= 10;
    }
    if print {
        digits.push(b'.');
    }
    buf.extend(digits);
    v
}

fn fmt_int(buf: &mut Vec<u8>, mut v: u64) {
    if v == 0 {
        buf.push(b'0');
        return;
    }
    while v > 0 {
        buf.push(b'0' + u8::try_from(v % 10).unwrap_or(0));
        v /= 10;
    }
}

/// `time.Duration.String`.
#[must_use]
pub fn format(d: Nanos) -> String {
    if d == 0 {
        return "0s".into();
    }
    let neg = d < 0;
    let mut u = d.unsigned_abs();
    // Construit à l'envers, puis on retourne le tampon.
    let mut buf: Vec<u8> = Vec::new();
    if u < 1_000_000_000 {
        let prec;
        if u < 1_000 {
            buf.extend(b"sn");
            fmt_int(&mut buf, u);
            if neg {
                buf.push(b'-');
            }
            buf.reverse();
            return String::from_utf8_lossy(&buf).into_owned();
        } else if u < 1_000_000 {
            prec = 3;
            buf.extend("µs".bytes().rev());
        } else {
            prec = 6;
            buf.extend(b"sm");
        }
        u = fmt_frac(&mut buf, u, prec);
        fmt_int(&mut buf, u);
    } else {
        buf.push(b's');
        u = fmt_frac(&mut buf, u, 9);
        fmt_int(&mut buf, u % 60);
        u /= 60;
        if u > 0 {
            buf.push(b'm');
            fmt_int(&mut buf, u % 60);
            u /= 60;
            if u > 0 {
                buf.push(b'h');
                fmt_int(&mut buf, u);
            }
        }
    }
    if neg {
        buf.push(b'-');
    }
    buf.reverse();
    String::from_utf8_lossy(&buf).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format() {
        for (s, want) in [
            ("120s", "2m0s"),
            ("1h2m3.5s", "1h2m3.5s"),
            ("0", "0s"),
            ("-1.5m", "-1m30s"),
            ("10ms", "10ms"),
            ("1500us", "1.5ms"),
            ("2µs", "2µs"),
            ("7ns", "7ns"),
            ("1.000000001s", "1.000000001s"),
        ] {
            assert_eq!(parse(s).map(format).as_deref(), Ok(want), "{s}");
        }
        assert!(parse("abc").is_err());
        assert!(parse("10").is_err());
        assert!(parse("").is_err());
        assert!(parse("1x").is_err());
        assert_eq!(format(DEFAULT_CALL_TIMEOUT), "2m0s");
    }
}
