//! Date and time for `--gawk`: `systime`, `mktime` and `strftime`.
//!
//! hawkr does not call the C library's `localtime`, `mktime` or `strftime`.
//! Those differ between glibc, musl and macOS, and musl's `strftime` is
//! slow.  Instead this module:
//!
//! * reads a TZif zone file once and caches the clock-change list;
//! * reads POSIX TZ strings such as `GMT+5` and `EST5EDT`;
//! * turns days into civil dates with Howard Hinnant's algorithm;
//! * formats dates in the C locale (English names).  Locale support can
//!   be added later by swapping the name tables.
//!
//! A **timestamp** is seconds since 1970-01-01 00:00:00 UTC.  Offsets
//! inside this module are seconds east of UTC, so London summer is +3600.

use std::collections::HashMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

/// Default `strftime` format: the same as gawk's `PROCINFO["strftime"]`.
pub const DEFAULT_STRFTIME: &[u8] = b"%a %b %e %H:%M:%S %Z %Y";

/// English abbreviated weekday names, Sunday first.  A later locale step
/// can replace this table.
const WDAY_ABBR: [&[u8]; 7] = [b"Sun", b"Mon", b"Tue", b"Wed", b"Thu", b"Fri", b"Sat"];
/// English full weekday names, Sunday first.
const WDAY_FULL: [&[u8]; 7] = [
    b"Sunday",
    b"Monday",
    b"Tuesday",
    b"Wednesday",
    b"Thursday",
    b"Friday",
    b"Saturday",
];
/// English abbreviated month names, January first.
const MON_ABBR: [&[u8]; 12] = [
    b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov", b"Dec",
];
/// English full month names, January first.
const MON_FULL: [&[u8]; 12] = [
    b"January",
    b"February",
    b"March",
    b"April",
    b"May",
    b"June",
    b"July",
    b"August",
    b"September",
    b"October",
    b"November",
    b"December",
];

/// One clock setting: offset, whether it is daylight time, and the
/// abbreviation `%Z` prints (`GMT`, `BST`, ...).
#[derive(Clone, Debug)]
struct State {
    off: i64,
    dst: bool,
    abbr: Vec<u8>,
}

/// How a POSIX TZ rule names the change day.
#[derive(Clone, Debug)]
enum RuleDay {
    /// `Mm.w.d`: month, week (5 = last), weekday (0 = Sunday).
    Mwd(i64, i64, i64),
    /// `Jn`: day 1..365, 29 February never counted.
    JulianNoLeap(i64),
    /// `n`: day 0..365, 29 February counted.
    DayOfYear(i64),
}

#[derive(Clone, Debug)]
struct Rule {
    day: RuleDay,
    /// Seconds after midnight, local wall time.
    time: i64,
}

#[derive(Clone, Debug)]
struct Posix {
    std: State,
    dst: Option<(State, Rule, Rule)>,
}

/// A loaded time zone.  Transitions are sorted UTC timestamps.
#[derive(Clone, Debug)]
struct Zone {
    trans: Vec<i64>,
    /// `states[i]` is the setting that starts at `trans[i]`.
    states: Vec<State>,
    /// Setting before the first transition.
    before: State,
    posix: Option<Posix>,
    /// Used when the file has no transitions and no POSIX footer.
    fixed: State,
    /// Distinct `(offset, daylight)` pairs, collected once when the zone
    /// is loaded.  `mktime` tries each pair; it must not walk the whole
    /// transition list on every call.
    cands: Vec<(i64, bool)>,
}

/// Broken-down local time, as `strftime` needs it.
struct Local {
    y: i64,
    m: i64,
    d: i64,
    hh: i64,
    mm: i64,
    ss: i64,
    /// 0 = Sunday.
    wd: i64,
    yday: i64,
    off: i64,
    /// Zone abbreviation.  Kept in full: a POSIX name can be longer than
    /// the short names `GMT` and `BST`.
    abbr: Vec<u8>,
    stamp: i64,
}

impl Local {
    fn abbr(&self) -> &[u8] {
        &self.abbr
    }
}

/// Result of `strftime`.  `OutOfRange` is the gawk quirk: the stored
/// result is empty, but concatenation uses the format string (owner D8).
#[derive(Debug)]
pub enum FormatOut {
    Text(Vec<u8>),
    Empty,
    OutOfRange,
}

/// Cached zone plus a scratch buffer, kept on the interpreter so a
/// `strftime` call does not re-read the zone file.
pub struct TimeCache {
    /// Last TZ key: `None` means TZ was unset.
    key: Option<Option<Vec<u8>>>,
    zone: Zone,
    zones: HashMap<Vec<u8>, Zone>,
    system: Option<Zone>,
    buf: Vec<u8>,
}

impl Default for TimeCache {
    fn default() -> Self {
        TimeCache {
            key: None,
            zone: utc_zone(b"UTC"),
            zones: HashMap::new(),
            system: None,
            buf: Vec::with_capacity(64),
        }
    }
}

impl TimeCache {
    /// Look up the zone for this TZ value, loading files only when the
    /// value has changed since the last call.
    fn zone_for(&mut self, tz: Option<&[u8]>) -> &Zone {
        // Compare against the stored key without allocating a new Vec on
        // every call.  The owned copy is made only when TZ has changed.
        let same = match (&self.key, tz) {
            (Some(None), None) => true,
            (Some(Some(prev)), Some(now)) => prev.as_slice() == now,
            _ => false,
        };
        if same {
            return &self.zone;
        }
        self.zone = load_tz(tz, &mut self.zones, &mut self.system);
        self.key = Some(tz.map(|t| t.to_vec()));
        &self.zone
    }
}

/// Current time in whole seconds since the epoch.
pub fn systime() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs() as f64)
}

fn utc_zone(abbr: &[u8]) -> Zone {
    let st = State {
        off: 0,
        dst: false,
        abbr: abbr.to_vec(),
    };
    finish_zone(Zone {
        trans: Vec::new(),
        states: Vec::new(),
        before: st.clone(),
        posix: None,
        fixed: st,
        cands: Vec::new(),
    })
}

/// Collect the distinct offsets `mktime` must try.  Order matches the
/// old per-call scan: before, fixed, each transition, then the POSIX
/// footer.  Explicit DST 0/1 uses the first matching candidate.
fn collect_cands(z: &Zone) -> Vec<(i64, bool)> {
    let mut v: Vec<(i64, bool)> = Vec::new();
    let mut add = |s: &State| {
        if !v.iter().any(|&(off, dst)| off == s.off && dst == s.dst) {
            v.push((s.off, s.dst));
        }
    };
    add(&z.before);
    add(&z.fixed);
    for s in &z.states {
        add(s);
    }
    if let Some(p) = &z.posix {
        add(&p.std);
        if let Some((d, _, _)) = &p.dst {
            add(d);
        }
    }
    v
}

fn finish_zone(mut z: Zone) -> Zone {
    z.cands = collect_cands(&z);
    z
}

fn load_tz(
    tz: Option<&[u8]>,
    cache: &mut HashMap<Vec<u8>, Zone>,
    system: &mut Option<Zone>,
) -> Zone {
    let Some(raw) = tz else {
        if system.is_none() {
            *system = Some(load_system_zone());
        }
        return system.clone().unwrap();
    };
    if raw.is_empty() {
        return utc_zone(b"Universal");
    }
    if let Some(z) = cache.get(raw) {
        return z.clone();
    }
    // Keep the map from growing without bound when a program invents a
    // new TZ value on every record.  Repeated values still hit the cache.
    if cache.len() >= 32 {
        cache.clear();
    }
    let zone = resolve_tz(raw);
    cache.insert(raw.to_vec(), zone.clone());
    zone
}

/// Read a zone file, refusing anything larger than a real TZif file.
/// `/dev/zero` never ends, so an unbounded read would hang.
fn read_zone_file(path: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = fs::File::open(bytes_to_path(path)).ok()?;
    let mut data = Vec::new();
    file.take(1 << 20).read_to_end(&mut data).ok()?;
    if data.len() == 1 << 20 {
        return None;
    }
    Some(data)
}

fn load_system_zone() -> Zone {
    if let Some(data) = read_zone_file(b"/etc/localtime")
        && let Some(z) = parse_tzif(&data)
    {
        return z;
    }
    utc_zone(b"UTC")
}

fn resolve_tz(raw: &[u8]) -> Zone {
    // A leading colon means "this is a file name", as in TZ=:Europe/London.
    let name = raw.strip_prefix(b":").unwrap_or(raw);
    if name.starts_with(b"/") {
        if let Some(data) = read_zone_file(name)
            && let Some(z) = parse_tzif(&data)
        {
            return z;
        }
        return invalid_zone(raw);
    }
    // Try the system zoneinfo directory, then a POSIX TZ string.
    let mut path = b"/usr/share/zoneinfo/".to_vec();
    path.extend_from_slice(name);
    if let Some(data) = read_zone_file(&path)
        && let Some(z) = parse_tzif(&data)
    {
        return z;
    }
    if let Ok(s) = std::str::from_utf8(name)
        && let Some(p) = parse_posix(s)
    {
        return posix_zone(p);
    }
    invalid_zone(raw)
}

fn bytes_to_path(b: &[u8]) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b))
}

/// glibc treats an unknown TZ name as UTC, but `%Z` still shows the name.
fn invalid_zone(name: &[u8]) -> Zone {
    // glibc's `%Z` for `Invalid/Zone` is `Invalid`: the text before `/`.
    let abbr = match name.iter().position(|&b| b == b'/') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    };
    utc_zone(abbr)
}

fn posix_zone(p: Posix) -> Zone {
    let fixed = p.std.clone();
    finish_zone(Zone {
        trans: Vec::new(),
        states: Vec::new(),
        before: p.std.clone(),
        posix: Some(p),
        fixed,
        cands: Vec::new(),
    })
}

fn be32(d: &[u8], o: usize) -> Option<i64> {
    let b = d.get(o..o + 4)?;
    Some(i32::from_be_bytes(b.try_into().ok()?) as i64)
}
fn be64(d: &[u8], o: usize) -> Option<i64> {
    let b = d.get(o..o + 8)?;
    Some(i64::from_be_bytes(b.try_into().ok()?))
}

fn cstr(d: &[u8], o: usize) -> Vec<u8> {
    if o >= d.len() {
        return Vec::new();
    }
    let end = d[o..]
        .iter()
        .position(|&b| b == 0)
        .map_or(d.len(), |p| o + p);
    d[o..end].to_vec()
}

/// Parse a TZif file (versions 1 to 3).  Returns `None` if the bytes are
/// not a zone file hawkr can read.
fn parse_tzif(d: &[u8]) -> Option<Zone> {
    if d.len() < 44 || &d[0..4] != b"TZif" {
        return None;
    }
    let v2 = d[4] != 0;
    let header = |o: usize| -> Option<[usize; 6]> {
        let mut c = [0usize; 6];
        for (k, slot) in c.iter_mut().enumerate() {
            // Counts are unsigned.  A negative `be32` would become a huge
            // length and panic when the vector is allocated.
            let n = be32(d, o + 20 + 4 * k)?;
            if n < 0 {
                return None;
            }
            *slot = n as usize;
        }
        Some(c)
    };
    let c1 = header(0)?;
    let (base, c, tsize) = if v2 {
        // Skip the version-1 block, then read the 64-bit header.
        let skip = 44usize
            .checked_add(c1[3].checked_mul(5)?)?
            .checked_add(c1[4].checked_mul(6)?)?
            .checked_add(c1[5])?
            .checked_add(c1[2].checked_mul(8)?)?
            .checked_add(c1[1])?
            .checked_add(c1[0])?;
        if skip > d.len() {
            return None;
        }
        (skip, header(skip)?, 8)
    } else {
        (0, c1, 4)
    };
    let (isut, isstd, leap, ntrans, ntype, nchar) = (c[0], c[1], c[2], c[3], c[4], c[5]);
    if ntype == 0 {
        return None;
    }
    let mut o = base + 44;
    let trans_bytes = ntrans.checked_mul(tsize)?;
    if o.checked_add(trans_bytes)? > d.len() {
        return None;
    }
    let mut trans = Vec::with_capacity(ntrans);
    for k in 0..ntrans {
        trans.push(if tsize == 8 {
            be64(d, o + 8 * k)?
        } else {
            be32(d, o + 4 * k)?
        });
    }
    o += ntrans * tsize;
    if o + ntrans > d.len() {
        return None;
    }
    let tidx: Vec<usize> = (0..ntrans).map(|k| d[o + k] as usize).collect();
    o += ntrans;
    let tbase = o;
    let type_bytes = ntype.checked_mul(6)?.checked_add(nchar)?;
    if tbase.checked_add(type_bytes)? > d.len() {
        return None;
    }
    let mut types = Vec::with_capacity(ntype);
    for k in 0..ntype {
        let p = tbase + 6 * k;
        types.push(State {
            off: be32(d, p)?,
            dst: d[p + 4] != 0,
            abbr: cstr(d, tbase + 6 * ntype + d[p + 5] as usize),
        });
    }
    o += ntype * 6 + nchar + leap * (tsize + 4) + isstd + isut;
    let posix = if v2 && o < d.len() && d[o] == b'\n' {
        let rest = &d[o + 1..];
        let end = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
        let s = std::str::from_utf8(&rest[..end]).ok()?;
        if s.is_empty() { None } else { parse_posix(s) }
    } else {
        None
    };
    let mut states = Vec::with_capacity(ntrans);
    for &i in &tidx {
        states.push(types.get(i)?.clone());
    }
    // Before the first transition: the first non-DST type, else type 0.
    let before = types.iter().find(|t| !t.dst).unwrap_or(&types[0]).clone();
    let fixed = types[0].clone();
    Some(finish_zone(Zone {
        trans,
        states,
        before,
        posix,
        fixed,
        cands: Vec::new(),
    }))
}

/// Parse a POSIX TZ string such as `GMT0BST,M3.5.0/1,M10.5.0` or `UTC0`.
fn parse_posix(s: &str) -> Option<Posix> {
    let b = s.as_bytes();
    let mut i = 0;
    fn name(b: &[u8], i: &mut usize) -> String {
        if *i < b.len() && b[*i] == b'<' {
            let start = *i + 1;
            while *i < b.len() && b[*i] != b'>' {
                *i += 1;
            }
            let n = String::from_utf8_lossy(&b[start..*i]).into_owned();
            if *i < b.len() {
                *i += 1;
            }
            n
        } else {
            let start = *i;
            while *i < b.len() && b[*i].is_ascii_alphabetic() {
                *i += 1;
            }
            String::from_utf8_lossy(&b[start..*i]).into_owned()
        }
    }
    // POSIX offsets are west of UTC, so the sign is flipped for our
    // "seconds east" convention.  `GMT+5` is five hours west, offset -5h.
    fn offset(b: &[u8], i: &mut usize) -> Option<i64> {
        let mut sign = 1;
        if *i < b.len() && (b[*i] == b'+' || b[*i] == b'-') {
            if b[*i] == b'-' {
                sign = -1;
            }
            *i += 1;
        }
        let start = *i;
        let mut v = [0i64; 3];
        let mut k = 0;
        loop {
            let s = *i;
            while *i < b.len() && b[*i].is_ascii_digit() {
                *i += 1;
            }
            if *i == s || k == 3 {
                break;
            }
            v[k] = std::str::from_utf8(&b[s..*i]).ok()?.parse().ok()?;
            // A zone offset hour fits in a day; a transition time may be
            // larger, but neither may overflow the later multiply.
            if v[k] > 24 * 7 {
                return None;
            }
            k += 1;
            if *i < b.len() && b[*i] == b':' {
                *i += 1;
            } else {
                break;
            }
        }
        if *i == start {
            return None;
        }
        let secs = v[0]
            .checked_mul(3600)?
            .checked_add(v[1].checked_mul(60)?)?
            .checked_add(v[2])?;
        Some(-sign * secs)
    }
    fn rule(b: &[u8], i: &mut usize) -> Option<Rule> {
        if *i >= b.len() || b[*i] != b',' {
            return None;
        }
        *i += 1;
        if *i >= b.len() {
            return None;
        }
        let day = if b[*i] == b'M' {
            *i += 1;
            let mut n = [0i64; 3];
            for (k, slot) in n.iter_mut().enumerate() {
                let s = *i;
                while *i < b.len() && b[*i].is_ascii_digit() {
                    *i += 1;
                }
                *slot = std::str::from_utf8(&b[s..*i]).ok()?.parse().ok()?;
                if k < 2 {
                    if *i >= b.len() || b[*i] != b'.' {
                        return None;
                    }
                    *i += 1;
                }
            }
            if !(1..=12).contains(&n[0]) || !(1..=5).contains(&n[1]) || !(0..=6).contains(&n[2]) {
                return None;
            }
            RuleDay::Mwd(n[0], n[1], n[2])
        } else if b[*i] == b'J' {
            *i += 1;
            let s = *i;
            while *i < b.len() && b[*i].is_ascii_digit() {
                *i += 1;
            }
            let n: i64 = std::str::from_utf8(&b[s..*i]).ok()?.parse().ok()?;
            if !(1..=365).contains(&n) {
                return None;
            }
            RuleDay::JulianNoLeap(n)
        } else {
            let s = *i;
            while *i < b.len() && b[*i].is_ascii_digit() {
                *i += 1;
            }
            if *i == s {
                return None;
            }
            let n: i64 = std::str::from_utf8(&b[s..*i]).ok()?.parse().ok()?;
            if !(0..=365).contains(&n) {
                return None;
            }
            RuleDay::DayOfYear(n)
        };
        let mut time = 7200;
        if *i < b.len() && b[*i] == b'/' {
            *i += 1;
            // A rule time is a clock time, not a zone offset: parse it
            // with the same reader, then undo the POSIX sign flip.
            time = offset(b, i).map(|v| -v)?;
        }
        Some(Rule { day, time })
    }
    let std_name = name(b, &mut i);
    if std_name.is_empty() {
        return None;
    }
    let std_off = offset(b, &mut i)?;
    let std = State {
        off: std_off,
        dst: false,
        abbr: std_name.into_bytes(),
    };
    if i >= b.len() {
        return Some(Posix { std, dst: None });
    }
    let dst_name = name(b, &mut i);
    if dst_name.is_empty() {
        return None;
    }
    let dst_off = offset(b, &mut i).unwrap_or(std_off + 3600);
    let (start, end) = if i < b.len() {
        (rule(b, &mut i)?, rule(b, &mut i)?)
    } else {
        // No rules: POSIX leaves this to the implementation.  glibc uses
        // the current US rules, which is what `EST5EDT` needs.
        (
            Rule {
                day: RuleDay::Mwd(3, 2, 0),
                time: 7200,
            },
            Rule {
                day: RuleDay::Mwd(11, 1, 0),
                time: 7200,
            },
        )
    };
    Some(Posix {
        std,
        dst: Some((
            State {
                off: dst_off,
                dst: true,
                abbr: dst_name.into_bytes(),
            },
            start,
            end,
        )),
    })
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

/// Days since 1970-01-01 from a civil date.  Month may be outside 1..12;
/// the caller normalises first, or Hinnant's formula is used only after
/// normalisation.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Civil date from days since 1970-01-01.  Division truncates toward
/// zero, as in the original C algorithm, so negative days work.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 0 = Sunday.  1970-01-01 was a Thursday (4).
fn weekday(days: i64) -> i64 {
    (days + 4).rem_euclid(7)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// The local wall time of a POSIX rule in `year`, as seconds since the
/// epoch counted as if the wall time were UTC.
fn rule_local(rule: &Rule, year: i64) -> i64 {
    let days = match rule.day {
        RuleDay::Mwd(m, w, wd) => {
            let first = days_from_civil(year, m, 1);
            let first_wd = weekday(first);
            let mut d = 1 + (wd - first_wd).rem_euclid(7) + (w - 1) * 7;
            let dim = days_in_month(year, m);
            while d > dim {
                d -= 7;
            }
            first + d - 1
        }
        RuleDay::JulianNoLeap(n) => {
            let mut d = days_from_civil(year, 1, 1) + n - 1;
            if is_leap(year) && n >= 60 {
                d += 1;
            }
            d
        }
        RuleDay::DayOfYear(n) => days_from_civil(year, 1, 1) + n,
    };
    days * 86400 + rule.time
}

impl Zone {
    /// Setting in force at UTC instant `t`.
    fn state_at(&self, t: i64) -> &State {
        if self.trans.is_empty() && self.posix.is_none() {
            return &self.fixed;
        }
        if !self.trans.is_empty() && t >= *self.trans.last().unwrap() {
            if let Some(p) = &self.posix {
                return self.posix_state(p, t);
            }
            return &self.states[self.states.len() - 1];
        }
        // Last transition <= t.  `partition_point` is a binary search.
        let i = self.trans.partition_point(|&x| x <= t);
        if i == 0 {
            if self.trans.is_empty()
                && let Some(p) = &self.posix
            {
                return self.posix_state(p, t);
            }
            return &self.before;
        }
        &self.states[i - 1]
    }

    fn posix_state<'a>(&'a self, p: &'a Posix, t: i64) -> &'a State {
        let Some((dst, start, end)) = &p.dst else {
            return &p.std;
        };
        // Year of the local standard time, so the rules land in the
        // right year near New Year.
        let local = t.checked_add(p.std.off).unwrap_or(t);
        let (year, _, _) = civil_from_days(local.div_euclid(86400));
        let start_utc = rule_local(start, year).saturating_sub(p.std.off);
        let end_utc = rule_local(end, year).saturating_sub(dst.off);
        let in_dst = if start_utc < end_utc {
            t >= start_utc && t < end_utc
        } else {
            t >= start_utc || t < end_utc
        };
        if in_dst { dst } else { &p.std }
    }

    /// Local wall time to UTC, like C `mktime`.
    ///
    /// `local` is the wall-clock time counted as if it were UTC.
    /// `isdst` is the datespec DST field: positive = daylight, 0 =
    /// standard, negative = work it out.
    ///
    /// Owner D13: when the hour is repeated and `isdst` is negative,
    /// pick the earlier occurrence (daylight time), with no dependence
    /// on a previous call.
    fn mktime_local(&self, local: i64, isdst: i32) -> Option<i64> {
        let cands = &self.cands;
        // Fits live on the stack.  A zone has only a handful of distinct
        // offsets; 16 is more than any real TZif type count we have seen.
        // A larger file still works: the heap vector is the fallback.
        let mut stack = [(0i64, false); 16];
        let mut heap: Vec<(i64, bool)> = Vec::new();
        let use_heap = cands.len() > stack.len();
        if use_heap {
            heap.reserve(cands.len());
        }
        let mut nf = 0usize;
        for &(off, dst) in cands {
            let t = local.checked_sub(off)?;
            let s = self.state_at(t);
            if s.off == off && s.dst == dst {
                let seen = if use_heap {
                    heap.iter().any(|f| f.0 == t)
                } else {
                    stack[..nf].iter().any(|f| f.0 == t)
                };
                if !seen {
                    if use_heap {
                        heap.push((t, dst));
                    } else {
                        stack[nf] = (t, dst);
                    }
                    nf += 1;
                }
            }
        }
        let fits: &[(i64, bool)] = if use_heap { &heap } else { &stack[..nf] };
        if fits.is_empty() {
            // No offset round-trips: the wall time is in a gap.
            return self.glibc_gap(local, isdst);
        }
        if isdst >= 0 {
            let want_dst = isdst > 0;
            if let Some(f) = fits.iter().find(|f| f.1 == want_dst) {
                return Some(f.0);
            }
            // A wall-clock fit exists, but with the other DST flag.
            // glibc then looks for a neighbouring time that has the
            // requested flag and applies that neighbour's offset.
            // The first matching flag in the zone table is the wrong
            // choice: for Europe/London the first non-DST entry is LMT.
            return self.offset_near(local, fits[0].0, want_dst);
        }
        if fits.len() == 1 {
            return Some(fits[0].0);
        }
        // Repeated hour, DST field negative: the earlier occurrence
        // (owner D13), which is the smaller timestamp.
        fits.iter().map(|f| f.0).min()
    }

    /// Resolve a wall time that no offset can represent, the way glibc
    /// `mktime` does on a fresh call (offset guess 0).
    ///
    /// The probe oscillates between the two sides of the gap.  glibc
    /// then keeps a side whose daylight flag differs from an explicit
    /// request.  If both sides already match a request for standard
    /// time, the probes run out and `mktime` fails.  That is why
    /// `Asia/Kathmandu` `1986 1 1 0 5 0 0` returns -1: the 1986 jump
    /// from +0530 to +0545 is a gap, and neither side is daylight time.
    fn glibc_gap(&self, local: i64, isdst: i32) -> Option<i64> {
        let mut t = local;
        let mut t1 = local;
        let mut t2 = local;
        let mut dst2 = false;
        let mut remaining = 6;
        loop {
            let s = self.state_at(t);
            let wall = t.checked_add(s.off)?;
            let dt = local.checked_sub(wall)?;
            if dt == 0 {
                return Some(t);
            }
            let cur_dst = s.dst;
            if t == t1 && t != t2 {
                let accept = if isdst < 0 {
                    // Prefer a daylight side when only one side is DST.
                    !dst2 || cur_dst
                } else {
                    (isdst > 0) != cur_dst
                };
                if accept {
                    return Some(t);
                }
            }
            remaining -= 1;
            if remaining == 0 {
                return None;
            }
            t1 = t2;
            t2 = t;
            t = t.checked_add(dt)?;
            dst2 = cur_dst;
        }
    }

    /// Apply an offset whose daylight flag matches `want_dst`, taken
    /// from a time near `start`.  This is the glibc `mktime` heuristic:
    /// probe both directions in steps of 601200 seconds, and if nothing
    /// matches, assume a one-hour daylight difference.
    fn offset_near(&self, local: i64, start: i64, want_dst: bool) -> Option<i64> {
        const STRIDE: i64 = 601_200;
        const DURATION_MAX: i64 = 457_243_209;
        let bound = DURATION_MAX / 2 + STRIDE;
        let mut delta = STRIDE;
        while delta < bound {
            for direction in [-1_i64, 1] {
                let Some(ot) = start.checked_add(delta * direction) else {
                    continue;
                };
                let s = self.state_at(ot);
                if s.dst == want_dst
                    && let Some(t) = local.checked_sub(s.off)
                {
                    return Some(t);
                }
            }
            delta += STRIDE;
        }
        // No matching flag nearby: one hour, as glibc does for a zone
        // that never used the requested flag (London before 1916).
        let got_dst = self.state_at(start).dst;
        let diff = match (want_dst, got_dst) {
            (false, true) => 3600,
            (true, false) => -3600,
            _ => 0,
        };
        start.checked_add(diff)
    }
}

/// Convert a timestamp to broken-down UTC or local time.  `None` if the
/// calendar cannot represent it (glibc `gmtime` / `localtime` fail).
fn break_down(cache: &mut TimeCache, t: i64, utc: bool, tz: Option<&[u8]>) -> Option<Local> {
    let (off, abbr) = if utc {
        (0, b"GMT".to_vec())
    } else {
        let z = cache.zone_for(tz);
        let s = z.state_at(t);
        (s.off, s.abbr.clone())
    };
    let l = t.checked_add(off)?;
    let days = l.div_euclid(86400);
    let secs = l.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    // glibc stores tm_year in a 32-bit int.  If year-1900 does not fit,
    // conversion fails and strftime returns "".
    let tm_year = y.checked_sub(1900)?;
    if tm_year < i32::MIN as i64 || tm_year > i32::MAX as i64 {
        return None;
    }
    let yday = days - days_from_civil(y, 1, 1);
    Some(Local {
        y,
        m,
        d,
        hh: secs / 3600,
        mm: secs / 60 % 60,
        ss: secs % 60,
        wd: weekday(days),
        yday,
        off,
        abbr,
        stamp: t,
    })
}

/// Year as glibc `strftime` prints it: `tm_year + 1900` in 32-bit math,
/// which wraps for years past 2147483647.
fn printed_year(y: i64) -> i64 {
    let tm_year = (y - 1900) as i32;
    tm_year.wrapping_add(1900) as i64
}

fn iso_week(local: &Local) -> (i64, i64) {
    // ISO week: week 1 is the week with the year's first Thursday.
    let days = days_from_civil(local.y, local.m, local.d);
    let wd = weekday(days); // 0 Sunday
    let iso_wd = if wd == 0 { 7 } else { wd }; // 1 Monday .. 7 Sunday
    let thursday = days + (4 - iso_wd);
    let (ty, _, _) = civil_from_days(thursday);
    let jan1 = days_from_civil(ty, 1, 1);
    let week = (thursday - jan1) / 7 + 1;
    (ty, week)
}

fn sunday_week(local: &Local) -> i64 {
    // %U: week 0 is days before the first Sunday.
    (local.yday + 7 - local.wd) / 7
}

fn monday_week(local: &Local) -> i64 {
    // %W: week 0 is days before the first Monday.
    let monday_based = if local.wd == 0 { 6 } else { local.wd - 1 };
    (local.yday + 7 - monday_based) / 7
}

fn put_num(buf: &mut Vec<u8>, mut v: i64, width: usize, pad: u8, plus: bool) {
    let neg = v < 0;
    if neg {
        v = -v;
    }
    let mut tmp = [0u8; 32];
    let mut n = 0;
    if v == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        while v > 0 {
            tmp[n] = b'0' + (v % 10) as u8;
            v /= 10;
            n += 1;
        }
    }
    let sign = if neg || plus { 1 } else { 0 };
    let digits = n;
    let pad_n = width.saturating_sub(digits + sign);
    // Zero padding puts the sign first: `%010s` of -1 is `00000000-1`.
    // Space padding keeps the sign next to the digits.
    if pad == b'0' {
        if neg {
            buf.push(b'-');
        } else if plus {
            buf.push(b'+');
        }
        for _ in 0..pad_n {
            buf.push(b'0');
        }
    } else {
        for _ in 0..pad_n {
            buf.push(pad);
        }
        if neg {
            buf.push(b'-');
        } else if plus {
            buf.push(b'+');
        }
    }
    for i in (0..n).rev() {
        buf.push(tmp[i]);
    }
}

fn put_text(buf: &mut Vec<u8>, s: &[u8], upper: bool) {
    if upper {
        for &b in s {
            buf.push(b.to_ascii_uppercase());
        }
    } else {
        buf.extend_from_slice(s);
    }
}

/// Fast path for the two formats the prototype timed.  The general
/// formatter still handles every other format string.
fn format_fixed(buf: &mut Vec<u8>, fmt: &[u8], local: &Local) -> bool {
    buf.clear();
    if fmt == b"%Y-%m-%d %H:%M:%S" {
        let y = printed_year(local.y);
        if (1000..=9999).contains(&y) {
            put_num(buf, y, 4, b'0', false);
        } else {
            put_num(buf, y, 0, b'0', false);
        }
        buf.push(b'-');
        put_num(buf, local.m, 2, b'0', false);
        buf.push(b'-');
        put_num(buf, local.d, 2, b'0', false);
        buf.push(b' ');
        put_num(buf, local.hh, 2, b'0', false);
        buf.push(b':');
        put_num(buf, local.mm, 2, b'0', false);
        buf.push(b':');
        put_num(buf, local.ss, 2, b'0', false);
        return true;
    }
    if fmt == DEFAULT_STRFTIME {
        buf.extend_from_slice(WDAY_ABBR[local.wd as usize]);
        buf.push(b' ');
        buf.extend_from_slice(MON_ABBR[(local.m - 1) as usize]);
        buf.push(b' ');
        put_num(buf, local.d, 2, b' ', false);
        buf.push(b' ');
        put_num(buf, local.hh, 2, b'0', false);
        buf.push(b':');
        put_num(buf, local.mm, 2, b'0', false);
        buf.push(b':');
        put_num(buf, local.ss, 2, b'0', false);
        buf.push(b' ');
        buf.extend_from_slice(local.abbr());
        buf.push(b' ');
        let y = printed_year(local.y);
        if (1000..=9999).contains(&y) {
            put_num(buf, y, 4, b'0', false);
        } else {
            put_num(buf, y, 0, b'0', false);
        }
        return true;
    }
    false
}

/// Format `local` with a C `strftime` format.  `None` means the result
/// would be too large (a huge width), matching gawk's empty string.
fn format_local(buf: &mut Vec<u8>, fmt: &[u8], local: &Local) -> Option<()> {
    buf.clear();
    // A NUL ends the format, as in C.
    let fmt = match fmt.iter().position(|&b| b == 0) {
        Some(i) => &fmt[..i],
        None => fmt,
    };
    let mut i = 0;
    while i < fmt.len() {
        if fmt[i] != b'%' {
            buf.push(fmt[i]);
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        if i >= fmt.len() {
            buf.push(b'%');
            break;
        }
        // Flags: `-` no pad, `_` space pad, `0` zero pad, `^`/`#` upper.
        let mut pad = 0u8; // 0 means "use the conversion's default"
        let mut no_pad = false;
        let mut upper = false;
        loop {
            if i >= fmt.len() {
                buf.extend_from_slice(&fmt[start..]);
                return Some(());
            }
            match fmt[i] {
                b'-' => {
                    no_pad = true;
                    i += 1;
                }
                b'_' => {
                    pad = b' ';
                    i += 1;
                }
                b'0' => {
                    pad = b'0';
                    i += 1;
                }
                b'^' | b'#' => {
                    upper = true;
                    i += 1;
                }
                _ => break,
            }
        }
        // Width.
        let mut width = 0usize;
        let width_start = i;
        while i < fmt.len() && fmt[i].is_ascii_digit() {
            width = width
                .saturating_mul(10)
                .saturating_add((fmt[i] - b'0') as usize);
            i += 1;
        }
        if width_start != i && width > 4096 {
            // A huge width makes gawk return "".
            return None;
        }
        if i >= fmt.len() {
            buf.extend_from_slice(&fmt[start..]);
            return Some(());
        }
        // Precision is not supported: copy the specifier as written.
        if fmt[i] == b'.' {
            i += 1;
            while i < fmt.len() && fmt[i].is_ascii_digit() {
                i += 1;
            }
            if i < fmt.len() {
                i += 1;
            }
            buf.extend_from_slice(&fmt[start..i]);
            continue;
        }
        let mut conv = fmt[i];
        i += 1;
        // E and O modifiers: some combinations act as the plain letter.
        if conv == b'E' || conv == b'O' {
            if i >= fmt.len() {
                buf.extend_from_slice(&fmt[start..]);
                return Some(());
            }
            let next = fmt[i];
            let ok = match conv {
                b'E' => matches!(next, b'c' | b'C' | b'x' | b'X' | b'y' | b'Y' | b'z' | b'u'),
                _ => matches!(
                    next,
                    b'C' | b'd'
                        | b'e'
                        | b'H'
                        | b'I'
                        | b'm'
                        | b'M'
                        | b'S'
                        | b'u'
                        | b'U'
                        | b'V'
                        | b'w'
                        | b'W'
                        | b'y'
                ),
            };
            if ok {
                conv = next;
                i += 1;
            } else {
                buf.extend_from_slice(&fmt[start..i + 1]);
                i += 1;
                continue;
            }
        }
        let y = printed_year(local.y);
        let hour12 = {
            let h = local.hh % 12;
            if h == 0 { 12 } else { h }
        };
        let default_pad = |zero: bool| {
            if no_pad {
                b'\0'
            } else if pad != 0 {
                pad
            } else if zero {
                b'0'
            } else {
                b' '
            }
        };
        let emit_num = |buf: &mut Vec<u8>, v: i64, def_w: usize, zero: bool| {
            let w = if width > 0 { width } else { def_w };
            let p = default_pad(zero);
            if no_pad {
                // `-` drops padding.  An explicit width still applies,
                // with spaces: `%-d` is `1`, `%-10Y` is `      2024`.
                let ww = if width > 0 { width } else { 0 };
                put_num(buf, v, ww, b' ', false);
            } else if p == 0 {
                put_num(buf, v, 0, b'0', false);
            } else {
                put_num(buf, v, w, p, false);
            }
        };
        let field_start = buf.len();
        match conv {
            b'%' => buf.push(b'%'),
            b'n' => buf.push(b'\n'),
            b't' => buf.push(b'\t'),
            b'a' => put_text(buf, WDAY_ABBR[local.wd as usize], upper),
            b'A' => put_text(buf, WDAY_FULL[local.wd as usize], upper),
            b'b' | b'h' => put_text(buf, MON_ABBR[(local.m - 1) as usize], upper),
            b'B' => put_text(buf, MON_FULL[(local.m - 1) as usize], upper),
            b'C' => emit_num(buf, y.div_euclid(100), 2, true),
            b'd' => emit_num(buf, local.d, 2, true),
            b'e' => emit_num(buf, local.d, 2, false),
            b'H' => emit_num(buf, local.hh, 2, true),
            b'I' => emit_num(buf, hour12, 2, true),
            b'k' => emit_num(buf, local.hh, 2, false),
            b'l' => emit_num(buf, hour12, 2, false),
            b'j' => emit_num(buf, local.yday + 1, 3, true),
            b'm' => emit_num(buf, local.m, 2, true),
            b'M' => emit_num(buf, local.mm, 2, true),
            b'S' => emit_num(buf, local.ss, 2, true),
            b'u' => emit_num(buf, if local.wd == 0 { 7 } else { local.wd }, 1, false),
            b'w' => emit_num(buf, local.wd, 1, false),
            b'U' => emit_num(buf, sunday_week(local), 2, true),
            b'W' => emit_num(buf, monday_week(local), 2, true),
            b'V' => {
                let (_, w) = iso_week(local);
                emit_num(buf, w, 2, true);
            }
            b'g' => {
                let (iy, _) = iso_week(local);
                emit_num(buf, iy.rem_euclid(100), 2, true);
            }
            b'G' => {
                let (iy, _) = iso_week(local);
                emit_num(buf, printed_year(iy), 4, true);
            }
            b'y' => emit_num(buf, y.rem_euclid(100), 2, true),
            b'Y' => {
                // glibc pads to 4 digits only for years 1000..9999.
                if (1000..=9999).contains(&y) && width == 0 && !no_pad && pad == 0 {
                    put_num(buf, y, 4, b'0', false);
                } else if width > 0 {
                    emit_num(buf, y, 4, true);
                } else {
                    put_num(buf, y, 0, b'0', false);
                }
            }
            b'p' => put_text(buf, if local.hh < 12 { b"AM" } else { b"PM" }, upper),
            b'P' => put_text(buf, if local.hh < 12 { b"am" } else { b"pm" }, upper),
            b'z' => {
                let off = local.off;
                let sign_neg = off < 0;
                let a = off.abs();
                buf.push(if sign_neg { b'-' } else { b'+' });
                put_num(buf, a / 3600, 2, b'0', false);
                put_num(buf, (a / 60) % 60, 2, b'0', false);
            }
            b'Z' => put_text(buf, local.abbr(), upper),
            b's' => put_num(buf, local.stamp, 0, b'0', false),
            b'D' => {
                put_num(buf, local.m, 2, b'0', false);
                buf.push(b'/');
                put_num(buf, local.d, 2, b'0', false);
                buf.push(b'/');
                put_num(buf, y.rem_euclid(100), 2, b'0', false);
            }
            b'F' => {
                // glibc prints year 0 as `0`, not `0000`.
                if (1000..=9999).contains(&y) {
                    put_num(buf, y, 4, b'0', false);
                } else {
                    put_num(buf, y, 0, b'0', false);
                }
                buf.push(b'-');
                put_num(buf, local.m, 2, b'0', false);
                buf.push(b'-');
                put_num(buf, local.d, 2, b'0', false);
            }
            b'R' => {
                put_num(buf, local.hh, 2, b'0', false);
                buf.push(b':');
                put_num(buf, local.mm, 2, b'0', false);
            }
            b'T' => {
                put_num(buf, local.hh, 2, b'0', false);
                buf.push(b':');
                put_num(buf, local.mm, 2, b'0', false);
                buf.push(b':');
                put_num(buf, local.ss, 2, b'0', false);
            }
            b'r' => {
                put_num(buf, hour12, 2, b'0', false);
                buf.push(b':');
                put_num(buf, local.mm, 2, b'0', false);
                buf.push(b':');
                put_num(buf, local.ss, 2, b'0', false);
                buf.push(b' ');
                buf.extend_from_slice(if local.hh < 12 { b"AM" } else { b"PM" });
            }
            b'X' => {
                put_num(buf, local.hh, 2, b'0', false);
                buf.push(b':');
                put_num(buf, local.mm, 2, b'0', false);
                buf.push(b':');
                put_num(buf, local.ss, 2, b'0', false);
            }
            b'x' => {
                put_num(buf, local.m, 2, b'0', false);
                buf.push(b'/');
                put_num(buf, local.d, 2, b'0', false);
                buf.push(b'/');
                put_num(buf, y.rem_euclid(100), 2, b'0', false);
            }
            b'c' => {
                // C locale: `Thu Jan  1 00:00:00 1970`
                put_text(buf, WDAY_ABBR[local.wd as usize], false);
                buf.push(b' ');
                put_text(buf, MON_ABBR[(local.m - 1) as usize], false);
                buf.push(b' ');
                put_num(buf, local.d, 2, b' ', false);
                buf.push(b' ');
                put_num(buf, local.hh, 2, b'0', false);
                buf.push(b':');
                put_num(buf, local.mm, 2, b'0', false);
                buf.push(b':');
                put_num(buf, local.ss, 2, b'0', false);
                buf.push(b' ');
                put_num(buf, y, 0, b'0', false);
            }
            _ => {
                // Unknown letter: copy from `%` through this byte.
                buf.extend_from_slice(&fmt[start..i]);
            }
        }
        // Width applies to the whole conversion, including text and
        // composite fields such as `%D`.  A numeric conversion may already
        // have padded itself to this width.
        let field_len = buf.len() - field_start;
        if width > field_len {
            let field = buf[field_start..].to_vec();
            buf.truncate(field_start);
            let fill = if pad == b'0' && !no_pad { b'0' } else { b' ' };
            // `-` suppresses the default pad; an explicit width still pads
            // on the left, as GNU `strftime` does for `%-10a`.
            buf.extend(std::iter::repeat_n(fill, width - field_len));
            buf.extend_from_slice(&field);
        }
        if buf.len() > 1_000_000 {
            return None;
        }
    }
    Some(())
}

/// Convert an awk number to a timestamp.  Fractions drop toward zero.
/// `Err(())` means the value does not fit in a 64-bit `time_t` (the
/// concatenation quirk).  `Ok(None)` is unused.
pub fn timestamp_from_num(n: f64) -> Option<i64> {
    if !n.is_finite() {
        return None;
    }
    // gawk compares the double with `(double)time_t_max`.  On a 64-bit
    // system that double is 2^63, so 2^63 itself is still "in range"
    // and then fails conversion.
    const MAX: f64 = i64::MAX as f64; // 2^63 as f64
    const MIN: f64 = i64::MIN as f64;
    if !(MIN..=MAX).contains(&n) {
        return None;
    }
    let t = n.trunc();
    if !(MIN..=MAX).contains(&t) {
        return None;
    }
    // 2^63 does not fit in i64; treat it as in range but unconvertible.
    if t >= 9223372036854775808.0 {
        return Some(i64::MAX);
    }
    Some(t as i64)
}

/// `strftime` for `--gawk`.
pub fn format_time(
    cache: &mut TimeCache,
    fmt: &[u8],
    stamp: f64,
    utc: bool,
    tz: Option<&[u8]>,
) -> FormatOut {
    if fmt.is_empty() {
        return FormatOut::Text(Vec::new());
    }
    let Some(t) = timestamp_from_num(stamp) else {
        return FormatOut::OutOfRange;
    };
    let Some(local) = break_down(cache, t, utc, tz) else {
        return FormatOut::Empty;
    };
    let mut buf = std::mem::take(&mut cache.buf);
    let ok = if format_fixed(&mut buf, fmt, &local) {
        Some(())
    } else {
        format_local(&mut buf, fmt, &local)
    };
    if ok.is_some() {
        // Hand the filled buffer to the caller and keep a fresh scratch
        // buffer, so the next call does not copy the bytes again.
        cache.buf = Vec::with_capacity(64);
        FormatOut::Text(buf)
    } else {
        buf.clear();
        cache.buf = buf;
        FormatOut::Empty
    }
}

/// Read one integer the way C `sscanf` does for `%ld` or `%d`.
/// Returns the value and how many bytes were used, or `None` if there
/// was no number.
fn scan_int(s: &[u8], i: &mut usize, long: bool) -> Option<i64> {
    while *i < s.len() && matches!(s[*i], b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r') {
        *i += 1;
    }
    if *i >= s.len() {
        return None;
    }
    let mut sign = 1i64;
    if s[*i] == b'+' || s[*i] == b'-' {
        if s[*i] == b'-' {
            sign = -1;
        }
        *i += 1;
    }
    let start = *i;
    let mut v: i128 = 0;
    let mut overflow = false;
    while *i < s.len() && s[*i].is_ascii_digit() {
        if !overflow {
            v = v * 10 + (s[*i] - b'0') as i128;
            if v > i64::MAX as i128 + 1 {
                overflow = true;
            }
        }
        *i += 1;
    }
    if *i == start {
        return None;
    }
    if overflow {
        // glibc `%ld` saturates; `%d` still wraps after we cast below.
        v = if sign < 0 {
            i64::MIN as i128
        } else {
            i64::MAX as i128
        };
        sign = 1;
    }
    let mut n = (sign as i128 * v) as i64;
    if !long {
        n = n as i32 as i64;
    }
    Some(n)
}

/// Parse a datespec and return a timestamp, or -1 on failure.
pub fn mktime(cache: &mut TimeCache, spec: &[u8], utc: bool, tz: Option<&[u8]>) -> f64 {
    // A NUL ends the string for sscanf.
    let spec = match spec.iter().position(|&b| b == 0) {
        Some(i) => &spec[..i],
        None => spec,
    };
    let mut i = 0;
    let Some(year) = scan_int(spec, &mut i, true) else {
        return -1.0;
    };
    let Some(month) = scan_int(spec, &mut i, false) else {
        return -1.0;
    };
    let Some(day) = scan_int(spec, &mut i, false) else {
        return -1.0;
    };
    let Some(hour) = scan_int(spec, &mut i, false) else {
        return -1.0;
    };
    let Some(minute) = scan_int(spec, &mut i, false) else {
        return -1.0;
    };
    let Some(second) = scan_int(spec, &mut i, false) else {
        return -1.0;
    };
    let dst = scan_int(spec, &mut i, false).unwrap_or(-1) as i32;
    let month_i = month as i32;
    // gawk 5.4.2 rejects these before calling mktime/timegm.
    if month_i == i32::MIN || year < i32::MIN as i64 + 1900 || year - 1900 > i32::MAX as i64 {
        return -1.0;
    }
    // Normalise month into 1..12, carrying into the year, the way mktime
    // does.  Use i64 so a wrapped 32-bit month still works.
    let y = year + (month - 1).div_euclid(12);
    let m = (month - 1).rem_euclid(12) + 1;
    // Day, hour, minute, second: convert to seconds from a civil start,
    // then add the leftover days.  `days_from_civil` wants month 1..12.
    let mut days = days_from_civil(y, m, 1) + (day - 1);
    let mut secs = hour * 3600 + minute * 60 + second;
    days += secs.div_euclid(86400);
    secs = secs.rem_euclid(86400);
    // Check the finished date, not the intermediate month carry: day 0
    // after month 13 can land back inside the 32-bit year range.
    let (final_year, _, _) = civil_from_days(days);
    if final_year < i32::MIN as i64 + 1900 || final_year - 1900 > i32::MAX as i64 {
        return -1.0;
    }
    let local = days * 86400 + secs;
    let stamp = if utc {
        local
    } else {
        let z = cache.zone_for(tz);
        match z.mktime_local(local, dst) {
            Some(t) => t,
            None => return -1.0,
        }
    };
    stamp as f64
}
