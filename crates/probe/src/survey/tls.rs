//! What a server's certificate says: when it is valid from and until, and whether it signed
//! itself. Read from its DER by hand (RFC 5280's TBSCertificate: version, serial, signature,
//! issuer, validity, subject), so that no certificate library comes in for three fields.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Certificate {
    /// Seconds since 1970, UTC.
    pub not_before: i64,
    pub not_after: i64,
    /// Issuer and subject are the same name.
    pub self_issued: bool,
}

/// One DER element: its tag and contents, and what follows it.
fn element(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let tag = *der.first()?;
    let first = *der.get(1)?;
    let (len, head) = if first < 0x80 {
        (first as usize, 2)
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for i in 0..n {
            len = (len << 8) | *der.get(2 + i)? as usize;
        }
        (len, 2 + n)
    };
    let body = der.get(head..head.checked_add(len)?)?;
    Some((tag, body, &der[head + len..]))
}

/// The certificate's validity and names, `None` when the DER is not a certificate.
pub fn parse(der: &[u8]) -> Option<Certificate> {
    let (0x30, cert, _) = element(der)? else {
        return None;
    };
    let (0x30, tbs, _) = element(cert)? else {
        return None;
    };
    let mut rest = tbs;
    // [0] version, optional
    if rest.first() == Some(&0xa0) {
        rest = element(rest)?.2;
    }
    let (_serial, _, r) = element(rest)?;
    let (_signature, _, r) = element(r)?;
    let (_, issuer, r) = element(r)?;
    let (0x30, validity, r) = element(r)? else {
        return None;
    };
    let (_, subject, _) = element(r)?;
    let (t1, before, v) = element(validity)?;
    let (t2, after, _) = element(v)?;
    Some(Certificate {
        not_before: time(t1, before)?,
        not_after: time(t2, after)?,
        self_issued: issuer == subject,
    })
}

/// UTCTime (YYMMDDHHMMSSZ) or GeneralizedTime (YYYYMMDDHHMMSSZ), to seconds since 1970.
fn time(tag: u8, b: &[u8]) -> Option<i64> {
    let s = std::str::from_utf8(b).ok()?;
    let s = s.strip_suffix('Z')?;
    let (year, rest) = match tag {
        0x17 if s.len() == 12 => {
            let yy: i64 = s[..2].parse().ok()?;
            (if yy >= 50 { 1900 + yy } else { 2000 + yy }, &s[2..])
        }
        0x18 if s.len() == 14 => (s[..4].parse().ok()?, &s[4..]),
        _ => return None,
    };
    let n = |i: usize| -> Option<i64> { rest.get(i..i + 2)?.parse().ok() };
    let (month, day, h, m, sec) = (n(0)?, n(2)?, n(4)?, n(6)?, n(8)?);
    Some(days_from_civil(year, month, day) * 86_400 + h * 3600 + m * 60 + sec)
}

/// Days since 1970-01-01 of a date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// A date (YYYY-MM-DD) from seconds since 1970, UTC.
pub fn date(secs: i64) -> String {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Now, in seconds since 1970.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A self-signed certificate made for this test (`openssl req -x509 -newkey ec
    /// -pkeyopt ec_paramgen_curve:prime256v1 -subj /CN=survey.test -days 30`), valid
    /// 2026-12-10 to 2027-01-09.
    const TEST_CERT: &[u8] = include_bytes!("../../data/test-cert.der");

    #[test]
    fn a_certificate_s_validity() {
        let c = parse(TEST_CERT).expect("a certificate");
        assert!(c.self_issued);
        assert_eq!(date(c.not_before), "2026-12-10");
        assert_eq!(date(c.not_after), "2027-01-09");
        assert_eq!((c.not_after - c.not_before) / 86_400, 30);
    }

    #[test]
    fn not_a_certificate() {
        assert_eq!(parse(b""), None);
        assert_eq!(parse(&[0x30, 0x82, 0xff]), None);
        assert_eq!(parse(&TEST_CERT[..40]), None);
    }

    #[test]
    fn dates() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(days_from_civil(2026, 12, 10) * 86_400, 1_796_860_800);
        assert_eq!(date(1_796_860_800), "2026-12-10");
        assert_eq!(time(0x17, b"491231235959Z"), Some(2_524_607_999));
        assert_eq!(
            time(0x18, b"20270109120000Z").map(date).as_deref(),
            Some("2027-01-09")
        );
        assert_eq!(time(0x17, b"2701"), None);
    }
}
