//! End-to-end tests for `--gawk` time functions: `systime`, `mktime`,
//! `strftime`, and `PROCINFO["strftime"]`.
//!
//! Each case runs twice: once on the default bytecode engine and once on
//! the tree walker (`HAWKR_VM=0`).  The two engines share the time code,
//! so they must print the same bytes.
//!
//! Expected output follows gawk 5.4.2 and the owner's decisions in the
//! approved Phase 4 specification.  Message-text tests check only stable
//! parts for now (`TODO(owner-wording)`): tighten them when the owner
//! approves the wording.

use std::io::Write;
use std::process::{Command, Stdio};

/// Extra environment for one run.  `tz` of `None` unsets `TZ`.
struct Env<'a> {
    tz: Option<&'a str>,
    locale: &'a str,
    extra: &'a [(&'a str, &'a str)],
}

impl Default for Env<'_> {
    fn default() -> Self {
        Env {
            tz: Some("UTC"),
            locale: "C",
            extra: &[],
        }
    }
}

/// Run hawkr once.  `walk` selects the tree walker.
fn hawkr_once(walk: bool, args: &[&str], input: &[u8], env: &Env<'_>) -> (Vec<u8>, Vec<u8>, i32) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hawkr"));
    cmd.env("LC_ALL", env.locale)
        .env("HAWKR_VM", if walk { "0" } else { "1" })
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match env.tz {
        Some(tz) => {
            cmd.env("TZ", tz);
        }
        None => {
            cmd.env_remove("TZ");
        }
    }
    for (k, v) in env.extra {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("hawkr runs");
    let _ = child.stdin.take().unwrap().write_all(input);
    let out = child.wait_with_output().expect("hawkr finishes");
    (out.stdout, out.stderr, out.status.code().unwrap_or(-1))
}

/// Run the same command on both engines and demand identical results.
fn both(args: &[&str], input: &[u8], env: &Env<'_>) -> (Vec<u8>, Vec<u8>, i32) {
    let vm = hawkr_once(false, args, input, env);
    let walk = hawkr_once(true, args, input, env);
    assert_eq!(
        vm,
        walk,
        "engines differed for {args:?}\nvm stdout: {:?}\nwalk stdout: {:?}\nvm stderr: {:?}\nwalk stderr: {:?}",
        String::from_utf8_lossy(&vm.0),
        String::from_utf8_lossy(&walk.0),
        String::from_utf8_lossy(&vm.1),
        String::from_utf8_lossy(&walk.1),
    );
    vm
}

fn both_c(args: &[&str], input: &[u8]) -> (Vec<u8>, Vec<u8>, i32) {
    both(args, input, &Env::default())
}

fn stdout_ok(args: &[&str], input: &[u8], want: &str) {
    stdout_ok_env(args, input, want, &Env::default());
}

fn stdout_ok_env(args: &[&str], input: &[u8], want: &str, env: &Env<'_>) {
    let (o, e, rc) = both(args, input, env);
    assert_eq!(rc, 0, "exit for {args:?}: {}", String::from_utf8_lossy(&e));
    assert_eq!(
        e,
        b"",
        "stderr for {args:?}: {}",
        String::from_utf8_lossy(&e)
    );
    assert_eq!(String::from_utf8_lossy(&o), want, "stdout for {args:?}");
}

fn gawk_prog(prog: &str) -> (Vec<u8>, Vec<u8>, i32) {
    both_c(&["--gawk", prog], b"")
}

fn gawk_ok(prog: &str, want: &str) {
    stdout_ok(&["--gawk", prog], b"", want);
}

fn gawk_ok_tz(tz: &str, prog: &str, want: &str) {
    stdout_ok_env(
        &["--gawk", prog],
        b"",
        want,
        &Env {
            tz: Some(tz),
            ..Env::default()
        },
    );
}

/// Syntax or runtime error: exit 2.  Message text is not final yet.
/// TODO(owner-wording): tighten these checks when the wording is approved.
fn err_exit2(args: &[&str], needles: &[&str]) {
    let (o, e, rc) = both_c(args, b"");
    assert_eq!(rc, 2, "exit for {args:?}: {}", String::from_utf8_lossy(&e));
    assert_eq!(o, b"", "stdout for {args:?}");
    let err = String::from_utf8_lossy(&e);
    assert!(
        err.starts_with("hawkr:"),
        "stderr prefix for {args:?}: {err}"
    );
    for n in needles {
        assert!(err.contains(n), "stderr for {args:?} missing {n:?}: {err}");
    }
}

fn london() -> Env<'static> {
    Env {
        tz: Some("Europe/London"),
        ..Env::default()
    }
}

fn new_york() -> Env<'static> {
    Env {
        tz: Some("America/New_York"),
        ..Env::default()
    }
}

// ---------------------------------------------------------------- A. POSIX

#[test]
fn a1_without_gawk_systime_is_not_a_function() {
    err_exit2(&["BEGIN { print systime() }"], &["systime"]);
}

#[test]
fn a2_without_gawk_user_strftime() {
    stdout_ok(
        &["BEGIN { print strftime(1) }\nfunction strftime(x) { return x + 1 }"],
        b"",
        "2\n",
    );
}

#[test]
fn a3_without_gawk_user_mktime() {
    stdout_ok(
        &["BEGIN { print mktime(1) }\nfunction mktime(x) { return x + 2 }"],
        b"",
        "3\n",
    );
}

#[test]
fn a4_without_gawk_user_systime() {
    stdout_ok(
        &["BEGIN { print systime() }\nfunction systime() { return 42 }"],
        b"",
        "42\n",
    );
}

#[test]
fn a5_without_gawk_names_are_ordinary() {
    stdout_ok(
        &[
            "BEGIN { strftime = 1; mktime = 2; systime = 3; PROCINFO = 4; print strftime, mktime, systime, PROCINFO }",
        ],
        b"",
        "1 2 3 4\n",
    );
}

#[test]
fn a6_without_gawk_strftime_is_concatenation() {
    // `strftime ("x")` is the unset variable strftime joined to "x".
    stdout_ok(&["BEGIN { print strftime (\"x\") }"], b"", "x\n");
}

#[test]
fn a7_csv_without_gawk_systime_is_still_ordinary() {
    err_exit2(&["--csv", "BEGIN { print systime() }"], &["systime"]);
}

// A8 is the existing suite: without --gawk, nothing may change.

// ---------------------------------------------------------------- B. flag

#[test]
fn b1_gawk_systime_is_recent() {
    // `print x > 1` would be a redirection, so the comparison is parenthesised.
    gawk_ok("BEGIN { print (systime() > 1700000000) }", "1\n");
}

#[test]
fn b2_gawk_twice_is_the_same_as_once() {
    stdout_ok(
        &[
            "--gawk",
            "--gawk",
            "BEGIN { print (systime() > 1700000000) }",
        ],
        b"",
        "1\n",
    );
}

#[test]
fn b3_gawk_combines_with_csv() {
    stdout_ok(
        &["--csv", "--gawk", "BEGIN { print strftime(\"%F\", 0, 1) }"],
        b"a,b\n",
        "1970-01-01\n",
    );
}

#[test]
fn b4_gawk_after_the_program_is_a_file_name() {
    let (o, e, rc) = both_c(&["{ print NF }", "--gawk"], b"a\n");
    // After the program, `--gawk` is a file name, as `--csv` is.
    assert_eq!(rc, 2, "{}", String::from_utf8_lossy(&e));
    let _ = o;
    let err = String::from_utf8_lossy(&e);
    assert!(err.contains("--gawk"), "{err}");
}

#[test]
fn b5_gawk_equals_value_is_unknown() {
    // TODO(owner-wording): `--gawk=1` currently uses the existing unknown-option message.
    err_exit2(&["--gawk=1", "BEGIN { print 1 }"], &["--gawk"]);
}

// ---------------------------------------------------------------- C. names

#[test]
fn c1_gawk_cannot_redefine_strftime() {
    err_exit2(
        &[
            "--gawk",
            "BEGIN { print strftime(1) }\nfunction strftime(x) { return x + 1 }",
        ],
        &["strftime"],
    );
}

#[test]
fn c2_gawk_cannot_redefine_systime() {
    err_exit2(
        &["--gawk", "function systime() { return 42 }"],
        &["systime"],
    );
}

#[test]
fn c3_gawk_systime_is_not_a_variable() {
    err_exit2(
        &["--gawk", "BEGIN { systime = 5; print systime }"],
        &["systime"],
    );
}

#[test]
fn c4_parameter_named_systime_shadows_the_builtin() {
    gawk_ok(
        "function f(systime) { return systime }\nBEGIN { print f(3) }",
        "3\n",
    );
}

#[test]
fn c5_shadowed_systime_cannot_be_called() {
    err_exit2(
        &[
            "--gawk",
            "function f(systime) { return systime() }\nBEGIN { print f(3) }",
        ],
        &["systime"],
    );
}

#[test]
fn c6_space_before_strftime_brackets_is_allowed() {
    gawk_ok("BEGIN { print strftime (\"%Y\", 0, 1) }", "1970\n");
}

#[test]
fn c7_strftime_without_brackets_is_an_error() {
    err_exit2(&["--gawk", "BEGIN { print strftime }"], &["strftime"]);
}

#[test]
fn c8_procinfo_is_an_array_under_gawk() {
    // Adjusted from the proposal: owner D4 adds PROCINFO under --gawk, so
    // assigning a single value is an error, as in gawk.
    err_exit2(
        &["--gawk", "BEGIN { PROCINFO = 7; print PROCINFO }"],
        &["PROCINFO"],
    );
}

#[test]
fn c9_parameter_named_mktime_and_strftime() {
    gawk_ok(
        "function f(mktime, strftime) { return mktime + strftime }\nBEGIN { print f(2, 3) }",
        "5\n",
    );
}

// ---------------------------------------------------------------- D. arity

#[test]
fn d1_systime_takes_no_arguments() {
    err_exit2(&["--gawk", "BEGIN { print systime(1) }"], &["systime"]);
}

#[test]
fn d2_mktime_needs_a_datespec() {
    err_exit2(&["--gawk", "BEGIN { print mktime() }"], &["mktime"]);
}

#[test]
fn d3_mktime_rejects_three_arguments() {
    err_exit2(
        &["--gawk", "BEGIN { print mktime(\"1970 1 1 0 0 0\", 1, 1) }"],
        &["mktime"],
    );
}

#[test]
fn d4_strftime_rejects_four_arguments() {
    err_exit2(
        &["--gawk", "BEGIN { print strftime(\"%Y\", 0, 1, 1) }"],
        &["strftime"],
    );
}

#[test]
fn d5_wrong_arity_is_found_even_in_dead_code() {
    err_exit2(
        &["--gawk", "BEGIN { if (0) print systime(1) }"],
        &["systime"],
    );
}

#[test]
fn d6_array_as_strftime_argument_is_an_error() {
    err_exit2(
        &["--gawk", "BEGIN { a[1] = 1; print strftime(a) }"],
        &["array"],
    );
}

// ---------------------------------------------------------------- E. systime

#[test]
fn e1_systime_is_whole_seconds_and_moves_forward() {
    gawk_ok(
        "BEGIN { a = systime(); \"sleep 0\" | getline; b = systime(); print (a > 1700000000), (a == int(a)), (b >= a) }",
        "1 1 1\n",
    );
}

#[test]
fn e2_strftime_s_is_close_to_systime() {
    gawk_ok(
        "BEGIN { print (strftime(\"%s\") - systime()) >= -1 }",
        "1\n",
    );
}

// ---------------------------------------------------------------- F. default format

#[test]
fn f1_default_date_format_at_epoch_utc() {
    gawk_ok(
        "BEGIN { print strftime(\"%a %b %e %H:%M:%S %Z %Y\", 0) }",
        "Thu Jan  1 00:00:00 UTC 1970\n",
    );
}

#[test]
fn f2_empty_format_with_utc_flag_is_empty() {
    gawk_ok("BEGIN { print \"[\" strftime(\"\", 0, 1) \"]\" }", "[]\n");
}

#[test]
fn f3_empty_format_local_is_empty() {
    gawk_ok("BEGIN { print \"[\" strftime(\"\", 0) \"]\" }", "[]\n");
}

#[test]
fn f4_uninitialized_timestamp_is_the_epoch() {
    gawk_ok("BEGIN { print strftime(\"%s\", missing) + 0 }", "0\n");
}

#[test]
fn f5_numeric_format_is_converted_to_a_string() {
    gawk_ok(
        "BEGIN { print \"[\" strftime(2024, 0, 1) \"]\" }",
        "[2024]\n",
    );
}

#[test]
fn f6_explicit_format_is_not_the_procinfo_default() {
    gawk_ok(
        "BEGIN { PROCINFO[\"strftime\"] = \"%Y/%m\"; print \"[\" strftime(\"%Y/%m\", 0, 1) \"]\" }",
        "[1970/01]\n",
    );
}

#[test]
fn f6b_procinfo_change_noargs_matches_gawk() {
    let (o, e, rc) = gawk_prog(
        "BEGIN { PROCINFO[\"strftime\"] = \"%Y/%m\"; print \"[\" strftime() \"]\"; print \"[\" strftime(PROCINFO[\"strftime\"], 0, 1) \"]\" }",
    );
    assert_eq!(rc, 0, "{}", String::from_utf8_lossy(&e));
    let out = String::from_utf8_lossy(&o);
    let mut lines = out.lines();
    let first = lines.next().unwrap();
    assert!(
        first.starts_with('[') && first.ends_with(']') && first.contains('/'),
        "{first}"
    );
    assert_eq!(lines.next(), Some("[1970/01]"));
}

#[test]
fn f7_procinfo_strftime_starts_as_the_default_format() {
    // Adjusted from the proposal: owner D4 adds PROCINFO["strftime"].
    gawk_ok(
        "BEGIN { print \"[\" PROCINFO[\"strftime\"] \"]\" }",
        "[%a %b %e %H:%M:%S %Z %Y]\n",
    );
}

#[test]
fn f8_strftime_no_args_matches_the_default_shape() {
    gawk_ok(
        "BEGIN { s = strftime(); print (s ~ /^[A-Z][a-z][a-z] [A-Z][a-z][a-z] [ 0-9][0-9] [0-9][0-9]:[0-9][0-9]:[0-9][0-9] UTC [0-9][0-9][0-9][0-9]$/) }",
        "1\n",
    );
}

#[test]
fn f9_procinfo_number_is_converted() {
    gawk_ok(
        "BEGIN { PROCINFO[\"strftime\"] = 12345; print \"[\" strftime() \"]\" }",
        "[12345]\n",
    );
}

#[test]
fn f10_deleted_procinfo_strftime_returns_to_the_builtin_default() {
    let (o, e, rc) = gawk_prog(
        // Print strftime() before reading PROCINFO["strftime"]: reading a
        // missing element creates it as empty, which would then become the
        // default format.
        "BEGIN { delete PROCINFO[\"strftime\"]; print (strftime() ~ /^[A-Z][a-z][a-z] /); print \"[\" PROCINFO[\"strftime\"] \"]\" }",
    );
    assert_eq!(rc, 0, "{}", String::from_utf8_lossy(&e));
    assert_eq!(String::from_utf8_lossy(&o), "1\n[]\n");
}

#[test]
fn f11_empty_procinfo_strftime_makes_strftime_empty() {
    gawk_ok(
        "BEGIN { PROCINFO[\"strftime\"] = \"\"; print \"[\" strftime() \"]\" }",
        "[]\n",
    );
}

#[test]
fn f12_strftime_format_only_uses_now() {
    gawk_ok(
        "BEGIN { a = systime(); s = strftime(\"%s\"); b = systime(); print (s >= a && s <= b) }",
        "1\n",
    );
}

// ---------------------------------------------------------------- G. timestamps

#[test]
fn g1_negative_timestamps() {
    gawk_ok(
        "BEGIN { print strftime(\"%F %T\", -1, 1); print strftime(\"%F %T\", -86400, 1) }",
        "1969-12-31 23:59:59\n1969-12-31 00:00:00\n",
    );
}

#[test]
fn g2_fractional_timestamps_drop_toward_zero() {
    gawk_ok(
        "BEGIN { print strftime(\"%F %T\", 1.9, 1); print strftime(\"%F %T\", -1.9, 1); print strftime(\"%F %T\", 0.5, 1); print strftime(\"%F %T\", -0.5, 1) }",
        "1970-01-01 00:00:01\n1969-12-31 23:59:59\n1970-01-01 00:00:00\n1970-01-01 00:00:00\n",
    );
}

#[test]
fn g3_string_timestamps_use_awk_numeric_conversion() {
    gawk_ok(
        "BEGIN { print \"[\" strftime(\"%F %T\", \"abc\", 1) \"]\"; print \"[\" strftime(\"%F %T\", \"100abc\", 1) \"]\"; print \"[\" strftime(\"%F %T\", \"\", 1) \"]\"; print \"[\" strftime(\"%F %T\", \" 100\", 1) \"]\" }",
        "[1970-01-01 00:00:00]\n[1970-01-01 00:01:40]\n[1970-01-01 00:00:00]\n[1970-01-01 00:01:40]\n",
    );
}

#[test]
fn g4_numeric_string_timestamp() {
    gawk_ok(
        "BEGIN { print strftime(\"%F %T\", \"86400\", 1) }",
        "1970-01-02 00:00:00\n",
    );
}

#[test]
fn g5_out_of_range_stored_result_is_empty() {
    gawk_ok(
        "BEGIN { x = strftime(\"%F %T\", 1e20, 1); print length(x), \"[\" x \"]\"; x = strftime(\"%F %T\", -1e20, 1); print length(x); x = strftime(\"%F %T\", 9223372036854775807, 1); print length(x) }",
        "0 []\n0\n0\n",
    );
}

#[test]
fn g6_out_of_range_concatenation_copies_gawk_quirk() {
    // Adjusted from the proposal: owner D8 copies gawk's concatenation quirk.
    gawk_ok(
        "BEGIN { print \"[\" strftime(\"%F %T\", 1e20, 1) \"]\"; print \"[\" (\"\" strftime(\"%F %T\", 1e20, 1)) \"]\" }",
        "%F %T]\n%F %T]\n",
    );
}

#[test]
fn g6b_quirk_length_of_empty_concat() {
    gawk_ok(
        "BEGIN { print length(\"\" strftime(\"%F %T\", 1e20, 1)) }",
        "5\n",
    );
}

#[test]
fn g6c_in_range_but_unconvertible_timestamp_is_empty_without_quirk() {
    // 1e18 fits in time_t, but the calendar conversion fails.  gawk then
    // returns a clean empty string, even in concatenation.
    gawk_ok(
        "BEGIN { print \"[\" strftime(\"%F %T\", 1e18, 1) \"]\" }",
        "[]\n",
    );
}

#[test]
fn g7_large_timestamps() {
    gawk_ok(
        "BEGIN { print strftime(\"%F %T\", 32503680000, 1); print strftime(\"%F %T\", 67768036191676799, 1); print strftime(\"%F %T\", -67768040609740800, 1) }",
        "3000-01-01 00:00:00\n\n-2147481748-01-01 00:00:00\n",
    );
}

#[test]
fn g8_year_zero_and_year_10000() {
    gawk_ok(
        "BEGIN { print strftime(\"%F %T\", -62167219200, 1); print strftime(\"%Y\", 253402300800, 1) }",
        "0-01-01 00:00:00\n10000\n",
    );
}

// ---------------------------------------------------------------- H. utc-flag

#[test]
fn h1_utc_flag_truth_london() {
    stdout_ok_env(
        &[
            "--gawk",
            "BEGIN {\n  v[1] = 0; v[2] = 1; v[3] = -1; v[4] = 0.5; v[5] = \"0\"; v[6] = \"1\"; v[7] = \"\"\n  v[8] = \"x\"; v[9] = \"0abc\"; v[10] = \"00\"; v[11] = \" 1\"; v[12] = missing\n  lab[1] = \"num 0\"; lab[2] = \"num 1\"; lab[3] = \"num -1\"; lab[4] = \"num 0.5\"; lab[5] = \"str 0\"; lab[6] = \"str 1\"; lab[7] = \"str empty\"\n  lab[8] = \"str x\"; lab[9] = \"str 0abc\"; lab[10] = \"str 00\"; lab[11] = \"str ' 1'\"; lab[12] = \"uninit\"\n  for (i = 1; i <= 12; i++)\n    printf \"%-10s strftime=%-4s mktime=%d iftrue=%d\\n\", lab[i], strftime(\"%Z\", 0, v[i]), mktime(\"2026 7 1 12 0 0\", v[i]), (v[i] ? 1 : 0)\n}",
        ],
        b"",
        "num 0      strftime=BST  mktime=1782903600 iftrue=0\nnum 1      strftime=GMT  mktime=1782907200 iftrue=1\nnum -1     strftime=GMT  mktime=1782907200 iftrue=1\nnum 0.5    strftime=GMT  mktime=1782907200 iftrue=1\nstr 0      strftime=GMT  mktime=1782907200 iftrue=1\nstr 1      strftime=GMT  mktime=1782907200 iftrue=1\nstr empty  strftime=BST  mktime=1782903600 iftrue=0\nstr x      strftime=GMT  mktime=1782907200 iftrue=1\nstr 0abc   strftime=GMT  mktime=1782907200 iftrue=1\nstr 00     strftime=GMT  mktime=1782907200 iftrue=1\nstr ' 1'   strftime=GMT  mktime=1782907200 iftrue=1\nuninit     strftime=BST  mktime=1782903600 iftrue=0\n",
        &london(),
    );
}

#[test]
fn h2_utc_flag_from_input_fields() {
    stdout_ok_env(
        &[
            "--gawk",
            "{ printf \"[%s] strftime=%s mktime=%d\\n\", $1, strftime(\"%Z\", 0, $1), mktime(\"2026 7 1 12 0 0\", $1) }",
        ],
        b"0\n1\n\nx\n0abc\n00\n",
        "[0] strftime=BST mktime=1782903600\n[1] strftime=GMT mktime=1782907200\n[] strftime=BST mktime=1782903600\n[x] strftime=GMT mktime=1782907200\n[0abc] strftime=GMT mktime=1782907200\n[00] strftime=BST mktime=1782903600\n",
        &london(),
    );
}

#[test]
fn h3_utc_flag_forces_gmt() {
    stdout_ok_env(
        &["--gawk", "BEGIN { print strftime(\"%Z %z\", 0, 1) }"],
        b"",
        "GMT +0000\n",
        &new_york(),
    );
}

// ---------------------------------------------------------------- I. mktime

fn mktime_utc(spec: &str, want: &str) {
    let prog = format!("BEGIN {{ printf \"%d\\n\", mktime(\"{spec}\", 1) }}");
    gawk_ok(&prog, want);
}

#[test]
fn i1_epoch() {
    mktime_utc("1970 1 1 0 0 0", "0\n");
}
#[test]
fn i2_2026_july() {
    mktime_utc("2026 7 1 12 0 0", "1782907200\n");
}
#[test]
fn i3_leap_2024() {
    mktime_utc("2024 2 29 0 0 0", "1709164800\n");
}
#[test]
fn i4_leap_2000() {
    mktime_utc("2000 2 29 0 0 0", "951782400\n");
}

#[test]
fn i5_too_few_fields() {
    gawk_ok(
        "BEGIN { print mktime(\"\", 1), mktime(\"2026\", 1), mktime(\"2026 7\", 1), mktime(\"2026 7 1\", 1), mktime(\"2026 7 1 12\", 1), mktime(\"2026 7 1 12 0\", 1) }",
        "-1 -1 -1 -1 -1 -1\n",
    );
}

#[test]
fn i6_trailing_text_is_ignored() {
    gawk_ok(
        "BEGIN { print mktime(\"1970 1 1 0 0 0 0 99\", 1), mktime(\"1970 1 1 0 0 0 junk\", 1), mktime(\"1970 1 1 0 0 0junk\", 1), mktime(\"1970 1 1 0 0 0.5\", 1), mktime(\"1970 1 1 0 0 0,0\", 1) }",
        "0 0 0 0 0\n",
    );
}

#[test]
fn i7_iso_datespec_fails() {
    mktime_utc("1970-01-01 00:00:00", "-1\n");
}
#[test]
fn i8_feb_30() {
    mktime_utc("2026 2 30 0 0 0", "1772409600\n");
}
#[test]
fn i9_month_13() {
    mktime_utc("2026 13 1 0 0 0", "1798761600\n");
}
#[test]
fn i10_month_0() {
    mktime_utc("2026 0 1 0 0 0", "1764547200\n");
}
#[test]
fn i11_day_0() {
    mktime_utc("2026 1 0 0 0 0", "1767139200\n");
}
#[test]
fn i12_hour_24() {
    mktime_utc("2026 1 1 24 0 0", "1767312000\n");
}
#[test]
fn i13_hour_minus_1() {
    mktime_utc("2026 1 1 -1 0 0", "1767222000\n");
}
#[test]
fn i14_minute_60() {
    mktime_utc("2026 1 1 0 60 0", "1767229200\n");
}
#[test]
fn i15_second_60() {
    mktime_utc("2026 1 1 0 0 60", "1767225660\n");
}
#[test]
fn i16_second_minus_1() {
    mktime_utc("2026 1 1 0 0 -1", "1767225599\n");
}
#[test]
fn i17_non_leap_feb_29() {
    mktime_utc("2025 2 29 0 0 0", "1740787200\n");
}
#[test]
fn i18_day_32() {
    mktime_utc("2026 1 32 0 0 0", "1769904000\n");
}
#[test]
fn i19_day_minus_1() {
    mktime_utc("2027 1 -1 0 0 0", "1798588800\n");
}

#[test]
fn i20_whitespace_separators() {
    gawk_ok(
        "BEGIN { print mktime(\" 2026 7 1 12 0 0\", 1), mktime(\"2026 7 1 12 0 0 \", 1), mktime(\"2026  7  1  12  0  0\", 1), mktime(\"\\t2026 7 1 12 0 0\", 1), mktime(\"2026\\t7 1 12 0 0\", 1), mktime(\"2026\\n7 1 12 0 0\", 1) }",
        "1782907200 1782907200 1782907200 1782907200 1782907200 1782907200\n",
    );
}

#[test]
fn i21_non_numeric_datespec() {
    gawk_ok(
        "BEGIN { print mktime(\"abc\", 1), mktime(\"2026 7 x 12 0 0\", 1), mktime(\"2026 7 1 12 0 x\", 1), mktime(\"x 2026 7 1 12 0 0\", 1) }",
        "-1 -1 -1 -1\n",
    );
}

#[test]
fn i22_leading_plus() {
    gawk_ok(
        "BEGIN { print mktime(\"+2026 7 1 12 0 0\", 1), mktime(\"2026 +7 1 12 0 0\", 1) }",
        "1782907200 1782907200\n",
    );
}

#[test]
fn i23_year_minus_1() {
    gawk_ok(
        "BEGIN { printf \"%d\\n\", mktime(\"-1 1 1 0 0 0\", 1) }",
        "-62198755200\n",
    );
}
#[test]
fn i24_month_minus_1() {
    mktime_utc("2026 -1 1 0 0 0", "1761955200\n");
}
#[test]
fn i25_second_before_epoch() {
    mktime_utc("1969 12 31 23 59 59", "-1\n");
}
#[test]
fn i26_two_seconds_before_epoch() {
    mktime_utc("1969 12 31 23 59 58", "-2\n");
}

#[test]
fn i27_leading_zeros() {
    gawk_ok(
        "BEGIN { print mktime(\"2026 07 01 12 00 00\", 1), mktime(\"02026 7 1 12 0 0\", 1) }",
        "1782907200 1782907200\n",
    );
}

#[test]
fn i28_octal_looking_seconds_are_decimal() {
    mktime_utc("2026 7 1 12 0 08", "1782907208\n");
}

#[test]
fn i29_year_0() {
    gawk_ok(
        "BEGIN { printf \"%d\\n\", mktime(\"0 1 1 0 0 0\", 1) }",
        "-62167219200\n",
    );
}
#[test]
fn i30_year_minus_100() {
    gawk_ok(
        "BEGIN { printf \"%d\\n\", mktime(\"-100 1 1 0 0 0\", 1) }",
        "-65322892800\n",
    );
}
#[test]
fn i31_year_10000() {
    gawk_ok(
        "BEGIN { printf \"%d\\n\", mktime(\"10000 1 1 0 0 0\", 1) }",
        "253402300800\n",
    );
}
#[test]
fn i32_year_int_max() {
    gawk_ok(
        "BEGIN { printf \"%d\\n\", mktime(\"2147483647 1 1 0 0 0\", 1) }",
        "67767976201996800\n",
    );
}
#[test]
fn i33_year_just_over_int_max() {
    gawk_ok(
        "BEGIN { printf \"%d\\n\", mktime(\"2147483648 1 1 0 0 0\", 1) }",
        "67767976233532800\n",
    );
}

#[test]
fn i34_year_too_small_or_sscanf_overflow() {
    gawk_ok(
        "BEGIN { print mktime(\"-2147483648 1 1 0 0 0\", 1), mktime(\"99999999999999999999 1 1 0 0 0\", 1) }",
        "-1 -1\n",
    );
}

#[test]
fn i35_month_overflow_wraps_like_sscanf() {
    gawk_ok(
        "BEGIN { printf \"%d\\n\", mktime(\"2026 99999999999 1 0 0 0\", 1) }",
        "3197121225696000\n",
    );
}

#[test]
fn i36_numeric_argument_is_not_a_datespec() {
    gawk_ok("BEGIN { print mktime(2026), mktime(1970) }", "-1 -1\n");
}

#[test]
fn i37_nul_ends_the_datespec() {
    gawk_ok(
        "BEGIN { print mktime(\"2026 7 1 12 0 0\\0 5\", 1) }",
        "1782907200\n",
    );
}

#[test]
fn i38_london_local_vs_utc() {
    stdout_ok_env(
        &[
            "--gawk",
            "BEGIN { print mktime(\"2026 7 1 12 0 0\"), mktime(\"2026 7 1 12 0 0\", 1), mktime(\"2026 1 1 12 0 0\"), mktime(\"2026 1 1 12 0 0\", 1) }",
        ],
        b"",
        "1782903600 1782907200 1767268800 1767268800\n",
        &london(),
    );
}

#[test]
fn i39_mktime_result_is_a_number() {
    gawk_ok(
        "BEGIN { t = mktime(\"2026 7 1 12 0 0\", 1); print strftime(\"%F %T\", t + 1, 1) }",
        "2026-07-01 12:00:01\n",
    );
}

// ---------------------------------------------------------------- J. zones

const TZ_PROG: &str = "BEGIN { print strftime(\"%F %T %z %Z\", 0); print strftime(\"%F %T %z %Z\", 1782907200); print mktime(\"2026 7 1 12 0 0\"); print mktime(\"2026 1 1 12 0 0\"); print strftime(\"%F %T %z %Z\", 0, 1) }";

#[test]
fn j1_tz_utc() {
    gawk_ok_tz(
        "UTC",
        TZ_PROG,
        "1970-01-01 00:00:00 +0000 UTC\n2026-07-01 12:00:00 +0000 UTC\n1782907200\n1767268800\n1970-01-01 00:00:00 +0000 GMT\n",
    );
}

#[test]
fn j2_tz_london() {
    gawk_ok_tz(
        "Europe/London",
        TZ_PROG,
        "1970-01-01 01:00:00 +0100 BST\n2026-07-01 13:00:00 +0100 BST\n1782903600\n1767268800\n1970-01-01 00:00:00 +0000 GMT\n",
    );
}

#[test]
fn j3_tz_new_york() {
    gawk_ok_tz(
        "America/New_York",
        TZ_PROG,
        "1969-12-31 19:00:00 -0500 EST\n2026-07-01 08:00:00 -0400 EDT\n1782921600\n1767286800\n1970-01-01 00:00:00 +0000 GMT\n",
    );
}

#[test]
fn j4_invalid_tz_is_utc_with_the_invalid_name() {
    gawk_ok_tz(
        "Invalid/Zone",
        TZ_PROG,
        "1970-01-01 00:00:00 +0000 Invalid\n2026-07-01 12:00:00 +0000 Invalid\n1782907200\n1767268800\n1970-01-01 00:00:00 +0000 GMT\n",
    );
}

#[test]
fn j5_empty_tz_is_universal() {
    gawk_ok_tz(
        "",
        TZ_PROG,
        "1970-01-01 00:00:00 +0000 Universal\n2026-07-01 12:00:00 +0000 Universal\n1782907200\n1767268800\n1970-01-01 00:00:00 +0000 GMT\n",
    );
}

#[test]
fn j6_posix_gmt_plus_5() {
    gawk_ok_tz(
        "GMT+5",
        TZ_PROG,
        "1969-12-31 19:00:00 -0500 GMT\n2026-07-01 07:00:00 -0500 GMT\n1782925200\n1767286800\n1970-01-01 00:00:00 +0000 GMT\n",
    );
}

#[test]
fn j7_posix_est5edt() {
    gawk_ok_tz(
        "EST5EDT",
        TZ_PROG,
        "1969-12-31 19:00:00 -0500 EST\n2026-07-01 08:00:00 -0400 EDT\n1782921600\n1767286800\n1970-01-01 00:00:00 +0000 GMT\n",
    );
}

#[test]
fn j8_colon_europe_london() {
    gawk_ok_tz(
        ":Europe/London",
        TZ_PROG,
        "1970-01-01 01:00:00 +0100 BST\n2026-07-01 13:00:00 +0100 BST\n1782903600\n1767268800\n1970-01-01 00:00:00 +0000 GMT\n",
    );
}

#[test]
fn j9_tz_file_path() {
    gawk_ok_tz(
        "/usr/share/zoneinfo/Asia/Tokyo",
        "BEGIN { print strftime(\"%F %T %z %Z\", 1782907200) }",
        "2026-07-01 21:00:00 +0900 JST\n",
    );
}

#[test]
fn j10_london_spring_gap() {
    gawk_ok_tz(
        "Europe/London",
        "BEGIN { for (h = 0; h <= 2; h++) { t = mktime(sprintf(\"2026 3 29 %d 30 0\", h)); print h, t, strftime(\"%F %T %z %Z\", t) } }",
        "0 1774744200 2026-03-29 00:30:00 +0000 GMT\n1 1774747800 2026-03-29 02:30:00 +0100 BST\n2 1774747800 2026-03-29 02:30:00 +0100 BST\n",
    );
}

#[test]
fn j11_london_autumn_repeat_uses_the_earlier_hour() {
    // Adjusted from the proposal: owner D13 picks the earlier (daylight)
    // occurrence when the DST field is -1.
    gawk_ok_tz(
        "Europe/London",
        "BEGIN { for (d = -1; d <= 1; d++) { t = mktime(sprintf(\"2026 10 25 1 30 0 %d\", d)); print d, t, strftime(\"%F %T %z %Z\", t) } t = mktime(\"2026 10 25 0 30 0\"); print strftime(\"%T %Z\", t); t = mktime(\"2026 10 25 2 30 0\"); print strftime(\"%T %Z\", t) }",
        "-1 1792888200 2026-10-25 01:30:00 +0100 BST\n0 1792891800 2026-10-25 01:30:00 +0000 GMT\n1 1792888200 2026-10-25 01:30:00 +0100 BST\n00:30:00 BST\n02:30:00 GMT\n",
    );
}

#[test]
fn j12_new_york_spring_gap() {
    gawk_ok_tz(
        "America/New_York",
        "BEGIN { for (h = 1; h <= 3; h++) { t = mktime(sprintf(\"2026 3 8 %d 30 0\", h)); print h, t, strftime(\"%F %T %z %Z\", t) } }",
        "1 1772951400 2026-03-08 01:30:00 -0500 EST\n2 1772955000 2026-03-08 03:30:00 -0400 EDT\n3 1772955000 2026-03-08 03:30:00 -0400 EDT\n",
    );
}

#[test]
fn j13_new_york_autumn_repeat() {
    gawk_ok_tz(
        "America/New_York",
        "BEGIN { for (d = -1; d <= 1; d++) { t = mktime(sprintf(\"2026 11 1 1 30 0 %d\", d)); print d, t, strftime(\"%F %T %z %Z\", t) } }",
        "-1 1793511000 2026-11-01 01:30:00 -0400 EDT\n0 1793514600 2026-11-01 01:30:00 -0500 EST\n1 1793511000 2026-11-01 01:30:00 -0400 EDT\n",
    );
}

#[test]
fn j14_utc_flag_ignores_the_spring_gap() {
    gawk_ok_tz(
        "Europe/London",
        "BEGIN { print mktime(\"2026 3 29 1 30 0\", 1), strftime(\"%F %T %z %Z\", mktime(\"2026 3 29 1 30 0\", 1), 1) }",
        "1774747800 2026-03-29 01:30:00 +0000 GMT\n",
    );
}

#[test]
fn j15_utc_flag_ignores_the_dst_field() {
    gawk_ok_tz(
        "Europe/London",
        "BEGIN { print mktime(\"2026 10 25 1 30 0 0\", 1), mktime(\"2026 10 25 1 30 0 1\", 1), mktime(\"2026 3 29 1 30 0 1\", 1) }",
        "1792891800 1792891800 1774747800\n",
    );
}

#[test]
fn j16_environ_tz_changes_at_run_time() {
    let (o, e, rc) = both(
        &[
            "--gawk",
            "BEGIN { print strftime(\"%F %T %Z\", 0); ENVIRON[\"TZ\"] = \"Asia/Tokyo\"; print strftime(\"%F %T %Z\", 0); print mktime(\"1970 1 1 0 0 0\"); ENVIRON[\"TZ\"] = \"America/New_York\"; print strftime(\"%F %T %Z\", 0); delete ENVIRON[\"TZ\"]; print strftime(\"%F %T %Z\", 0) }",
        ],
        b"",
        &Env::default(),
    );
    assert_eq!(rc, 0, "{}", String::from_utf8_lossy(&e));
    let out = String::from_utf8_lossy(&o);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "1970-01-01 00:00:00 UTC");
    assert_eq!(lines[1], "1970-01-01 09:00:00 JST");
    assert_eq!(lines[2], "-32400");
    assert_eq!(lines[3], "1969-12-31 19:00:00 EST");
    // After delete, the system zone is used.  Compare with a run that never
    // had TZ set, so the test does not assume London.
    let (sys, _, rc) = both(
        &["--gawk", "BEGIN { print strftime(\"%F %T %Z\", 0) }"],
        b"",
        &Env {
            tz: None,
            ..Env::default()
        },
    );
    assert_eq!(rc, 0);
    assert_eq!(lines[4], String::from_utf8_lossy(&sys).trim_end());
}

#[test]
fn j17_empty_tz_then_delete_restores_the_system_zone() {
    let (o, e, rc) = both(
        &[
            "--gawk",
            "BEGIN { print strftime(\"%T %Z\", 0); ENVIRON[\"TZ\"] = \"\"; print strftime(\"%T %Z\", 0); ENVIRON[\"TZ\"] = \"Europe/London\"; print strftime(\"%T %Z\", 0); delete ENVIRON[\"TZ\"]; print strftime(\"%T %Z\", 0); print \"[\" ENVIRON[\"TZ\"] \"]\" }",
        ],
        b"",
        &new_york(),
    );
    assert_eq!(rc, 0, "{}", String::from_utf8_lossy(&e));
    let out = String::from_utf8_lossy(&o);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "19:00:00 EST");
    assert_eq!(lines[1], "00:00:00 Universal");
    assert_eq!(lines[2], "01:00:00 BST");
    let (sys, _, rc) = both(
        &["--gawk", "BEGIN { print strftime(\"%T %Z\", 0) }"],
        b"",
        &Env {
            tz: None,
            ..Env::default()
        },
    );
    assert_eq!(rc, 0);
    assert_eq!(lines[3], String::from_utf8_lossy(&sys).trim_end());
    assert_eq!(lines[4], "[]");
}

#[test]
fn j18_utc0_and_tz_unset_probe() {
    gawk_ok_tz(
        "UTC0",
        TZ_PROG,
        "1970-01-01 00:00:00 +0000 UTC\n2026-07-01 12:00:00 +0000 UTC\n1782907200\n1767268800\n1970-01-01 00:00:00 +0000 GMT\n",
    );
}

// ---------------------------------------------------------------- K. locale

const LOCALE_PROG: &str = "BEGIN { print strftime(\"%c|%x|%X|%a|%A|%b|%B|%p|%r\", 0, 1) }";
const LOCALE_WANT: &str =
    "Thu Jan  1 00:00:00 1970|01/01/70|00:00:00|Thu|Thursday|Jan|January|AM|12:00:00 AM\n";

#[test]
fn k1_c_locale() {
    gawk_ok(LOCALE_PROG, LOCALE_WANT);
}

#[test]
fn k2_c_utf8_locale() {
    stdout_ok_env(
        &["--gawk", LOCALE_PROG],
        b"",
        LOCALE_WANT,
        &Env {
            locale: "C.UTF-8",
            ..Env::default()
        },
    );
}

#[test]
fn k3_french_locale_still_english_for_now() {
    stdout_ok_env(
        &["--gawk", LOCALE_PROG],
        b"",
        LOCALE_WANT,
        &Env {
            locale: "fr_FR.UTF-8",
            ..Env::default()
        },
    );
}

#[test]
fn k4_japanese_locale_still_english_for_now() {
    stdout_ok_env(
        &["--gawk", LOCALE_PROG],
        b"",
        LOCALE_WANT,
        &Env {
            locale: "ja_JP.UTF-8",
            ..Env::default()
        },
    );
}

#[test]
fn k5_lang_alone_still_english_for_now() {
    stdout_ok_env(
        &["--gawk", "BEGIN { print strftime(\"%A %B\", 0, 1) }"],
        b"",
        "Thursday January\n",
        &Env {
            tz: Some("UTC"),
            locale: "C",
            extra: &[("LANG", "de_DE.UTF-8")],
        },
    );
}

// ---------------------------------------------------------------- L. conversions

#[test]
fn l1_every_conversion_letter() {
    gawk_ok(
        "BEGIN { for (i = 0; i < 256; i++) { c = sprintf(\"%c\", i); if (c ~ /[A-Za-z]/) printf \"%%%s [%s]\\n\", c, strftime(\"%\" c, 1704112245, 1) } }",
        "%A [Monday]\n%B [January]\n%C [20]\n%D [01/01/24]\n%E [%E]\n%F [2024-01-01]\n%G [2024]\n%H [12]\n%I [12]\n%J [%J]\n%K [%K]\n%L [%L]\n%M [30]\n%N [%N]\n%O [%O]\n%P [pm]\n%Q [%Q]\n%R [12:30]\n%S [45]\n%T [12:30:45]\n%U [00]\n%V [01]\n%W [01]\n%X [12:30:45]\n%Y [2024]\n%Z [GMT]\n%a [Mon]\n%b [Jan]\n%c [Mon Jan  1 12:30:45 2024]\n%d [01]\n%e [ 1]\n%f [%f]\n%g [24]\n%h [Jan]\n%i [%i]\n%j [001]\n%k [12]\n%l [12]\n%m [01]\n%n [\n]\n%o [%o]\n%p [PM]\n%q [%q]\n%r [12:30:45 PM]\n%s [1704112245]\n%t [\t]\n%u [1]\n%v [%v]\n%w [1]\n%x [01/01/24]\n%y [24]\n%z [+0000]\n",
    );
}

#[test]
fn l2_london_z_and_zone_name() {
    gawk_ok_tz(
        "Europe/London",
        "BEGIN { print strftime(\"%z %Z\", 1704112245); print strftime(\"%z %Z\", 1719837045); print strftime(\"%z %Z\", 1704112245, 1) }",
        "+0000 GMT\n+0100 BST\n+0000 GMT\n",
    );
}

#[test]
fn l3_e_and_o_modifiers() {
    gawk_ok(
        "BEGIN { n = split(\"c C x X y Y d e H I m M S u U V w W\", a); for (i = 1; i <= n; i++) printf \"%%E%s [%s] %%O%s [%s]\\n\", a[i], strftime(\"%E\" a[i], 1704112245, 1), a[i], strftime(\"%O\" a[i], 1704112245, 1) }",
        "%Ec [Mon Jan  1 12:30:45 2024] %Oc [%Oc]\n%EC [20] %OC [20]\n%Ex [01/01/24] %Ox [%Ox]\n%EX [12:30:45] %OX [%OX]\n%Ey [24] %Oy [24]\n%EY [2024] %OY [%OY]\n%Ed [%Ed] %Od [01]\n%Ee [%Ee] %Oe [ 1]\n%EH [%EH] %OH [12]\n%EI [%EI] %OI [12]\n%Em [%Em] %Om [01]\n%EM [%EM] %OM [30]\n%ES [%ES] %OS [45]\n%Eu [1] %Ou [1]\n%EU [%EU] %OU [00]\n%EV [%EV] %OV [01]\n%Ew [%Ew] %Ow [1]\n%EW [%EW] %OW [01]\n",
    );
}

#[test]
fn l4_flags_and_width() {
    gawk_ok(
        "BEGIN { print strftime(\"%-d|%_d|%0d|%10Y|%-10Y|%^a|%#a|%^B|%.3S\", 1704112245, 1) }",
        "1| 1|01|0000002024|      2024|MON|MON|JANUARY|%.3S\n",
    );
}

#[test]
fn l5_trailing_percent_and_unknown() {
    gawk_ok(
        "BEGIN { print \"[\" strftime(\"%\", 0, 1) \"]\"; print \"[\" strftime(\"%Y%\", 0, 1) \"]\"; print \"[\" strftime(\"%Q|%L|%@\", 0, 1) \"]\"; print \"[\" strftime(\"%Ez\", 0, 1) \"]\"; print \"[\" strftime(\"%-\" , 0, 1) \"]\" }",
        "[%]\n[1970%]\n[%Q|%L|%@]\n[+0000]\n[%-]\n",
    );
}

#[test]
fn l6_nul_ends_the_format() {
    gawk_ok(
        "BEGIN { x = strftime(\"%Y\\0%m\", 0, 1); print length(x), \"[\" x \"]\" }",
        "4 [1970]\n",
    );
}

#[test]
fn l7_percent_newline_tab() {
    gawk_ok(
        "BEGIN { print strftime(\"100%% %Y [%n] [%t]\", 0, 1) }",
        "100% 1970 [\n] [\t]\n",
    );
}

#[test]
fn l8_percent_s_is_the_timestamp() {
    gawk_ok(
        "BEGIN { print strftime(\"%s\", -5, 1), strftime(\"%s\", 1704112245, 1) }",
        "-5 1704112245\n",
    );
}

#[test]
fn l9_huge_width_gives_empty() {
    gawk_ok(
        "BEGIN { x = strftime(\"%\" \"2000000000\" \"Y\", 0, 1); print length(x) }",
        "0\n",
    );
}

#[test]
fn l10_k_l_p_are_supported() {
    gawk_ok(
        "BEGIN { print strftime(\"%k|%l|%P\", 1704112245, 1) }",
        "12|12|pm\n",
    );
}

// ---------------------------------------------------------------- M. srand

#[test]
fn m1_srand_previous_seed_unchanged() {
    stdout_ok(
        &["BEGIN { print srand(5); print srand(7); print srand(5) }"],
        b"",
        "0\n5\n7\n",
    );
}

#[test]
fn m2_srand_from_time_unchanged() {
    stdout_ok(
        &["BEGIN { a = srand(); b = srand(); print (b > 1700000000) }"],
        b"",
        "1\n",
    );
}

#[test]
fn dump_bytecode_sees_gawk() {
    let (o, e, rc) = both_c(
        &[
            "--dump-bytecode",
            "--gawk",
            "BEGIN { print strftime(\"%Y\", 0, 1) }",
        ],
        b"",
    );
    assert_eq!(rc, 0, "{}", String::from_utf8_lossy(&e));
    let text = String::from_utf8_lossy(&o);
    assert!(text.contains("BEGIN"), "{text}");
    assert!(!text.contains("1970"), "{text}");
}

#[test]
fn procinfo_tz_does_not_change_the_zone() {
    gawk_ok(
        "BEGIN { print \"[\" PROCINFO[\"TZ\"] \"]\"; PROCINFO[\"TZ\"] = \"Asia/Tokyo\"; print strftime(\"%F %T %Z\", 0) }",
        "[]\n1970-01-01 00:00:00 UTC\n",
    );
}

#[test]
fn without_gawk_procinfo_index_is_ordinary() {
    stdout_ok(
        &["BEGIN { PROCINFO[\"strftime\"] = \"x\"; print PROCINFO[\"strftime\"] }"],
        b"",
        "x\n",
    );
}

// CodeRabbit findings: each case failed before the matching fix.

#[test]
fn review_shadowed_systime_getline_reads_the_parameter() {
    stdout_ok(
        &[
            "--gawk",
            "function f(systime) { getline systime; return systime }\nBEGIN { print f() }",
        ],
        b"7\n",
        "7\n",
    );
}

#[test]
fn review_shadowed_name_with_space_before_paren_concatenates() {
    gawk_ok(
        "function f(systime) { return systime (2) }\nBEGIN { print f(3) }",
        "32\n",
    );
}

#[test]
fn review_shadowed_name_in_delete_in_and_for() {
    gawk_ok(
        "function f(systime,    k) { systime[1] = 4; delete systime[1]; for (k in systime) return 0; return (1 in systime) }\nBEGIN { print f() }",
        "0\n",
    );
}

#[test]
fn review_long_zone_abbreviation_is_not_truncated() {
    stdout_ok_env(
        &["--gawk", "BEGIN { print strftime(\"%Z\", 0) }"],
        b"",
        "ABCDEFGHIJKLMNOPQ\n",
        &Env {
            tz: Some("ABCDEFGHIJKLMNOPQ0"),
            ..Env::default()
        },
    );
}

#[test]
fn review_negative_century_uses_floor_division() {
    gawk_ok("BEGIN { print strftime(\"%C\", -62198755200, 1) }", "-1\n");
}

#[test]
fn review_zero_pad_puts_the_sign_first() {
    gawk_ok(
        "BEGIN { print \"[\" strftime(\"%010s\", -1, 1) \"]\" }",
        "[00000000-1]\n",
    );
}

#[test]
fn review_width_applies_to_the_whole_conversion() {
    gawk_ok(
        "BEGIN { print \"[\" strftime(\"%10a\", 0, 1) \"][\" strftime(\"%4D\", 0, 1) \"]\" }",
        "[       Thu][01/01/70]\n",
    );
}

#[test]
fn review_strftime_converts_the_format_before_later_arguments() {
    gawk_ok(
        "BEGIN { CONVFMT = \"%.6g\"; print strftime(1.234567, CONVFMT = \"%.2f\") }",
        "1.23457\n",
    );
}

#[test]
fn review_explicit_standard_time_in_summer() {
    stdout_ok_env(
        &[
            "--gawk",
            "BEGIN { print mktime(\"2024 07 01 12 00 00 0\") }",
        ],
        b"",
        "1719835200\n",
        &Env {
            tz: Some("AAA0BBB,M3.2.0,M11.1.0"),
            ..Env::default()
        },
    );
}

#[test]
fn review_repeated_hour_picks_the_earlier_timestamp() {
    // Owner D13: the earlier occurrence, even when daylight saving is negative.
    stdout_ok_env(
        &[
            "--gawk",
            "BEGIN { print mktime(\"2024 10 27 01 30 00 -1\") }",
        ],
        b"",
        "1729989000\n",
        &Env {
            tz: Some("IST-1GMT0,M10.5.0,M3.5.0/1"),
            ..Env::default()
        },
    );
}

#[test]
fn review_month_carry_past_the_year_limit_fails() {
    gawk_ok(
        "BEGIN { print mktime(\"2147485547 13 01 00 00 00\", 1) }",
        "-1\n",
    );
}

#[test]
fn review_hostile_tz_and_datespec_do_not_crash() {
    let cases = [
        (
            "AAA9223372036854775807",
            "BEGIN { print strftime(\"%Z\", 0) }",
        ),
        (
            "AAA0BBB,M3.9223372036854775807.0,M11.1.0",
            "BEGIN { print strftime(\"%Z\", 1704112245) }",
        ),
        (
            "AAA-1BBB,M3.2.0,M11.1.0",
            "BEGIN { print \"[\" strftime(\"%Y\", 9223372036854775808) \"]\" }",
        ),
        (
            "UTC",
            "BEGIN { print mktime(\"999999999999999999999999999999999999999 1 1 0 0 0\", 1) }",
        ),
    ];
    for (tz, prog) in cases {
        let (o, e, rc) = both(
            &["--gawk", prog],
            b"",
            &Env {
                tz: Some(tz),
                ..Env::default()
            },
        );
        assert_ne!(
            rc,
            -1,
            "crashed for TZ={tz}: {}",
            String::from_utf8_lossy(&e)
        );
        assert!(
            !String::from_utf8_lossy(&e).contains("internal error"),
            "TZ={tz}: {}",
            String::from_utf8_lossy(&e)
        );
        let _ = o;
        assert!(rc == 0 || rc == 2, "TZ={tz} rc={rc}");
    }
}

#[test]
fn review_minus_width_text_pads_on_the_left() {
    gawk_ok(
        "BEGIN { print \"[\" strftime(\"%-10a\", 0, 1) \"]\" }",
        "[       Thu]\n",
    );
}

#[test]
fn review_day_zero_after_month_carry_can_stay_in_range() {
    gawk_ok(
        "BEGIN { printf \"%d %d\\n\", mktime(\"2147485547 13 00 00 00 00\", 1), mktime(\"2147485547 13 01 00 00 00\", 1) }",
        "67768036191590400 -1\n",
    );
}

#[test]
fn mktime_london_historical_double_summer_and_wartime_standard() {
    // Europe/London has more than the modern GMT/BST pair: 1941 used
    // double summer time (+02, BDST) and 1942 winter stayed on BST
    // (+01, not daylight).  mktime must still try those offsets after
    // the candidate list is built once at zone load.
    gawk_ok_tz(
        "Europe/London",
        "BEGIN { print mktime(\"1941 7 1 12 0 0\"), strftime(\"%F %T %z %Z\", mktime(\"1941 7 1 12 0 0\")); print mktime(\"1942 1 1 12 0 0\"), strftime(\"%F %T %z %Z\", mktime(\"1942 1 1 12 0 0\")); for (d = -1; d <= 1; d++) { t = mktime(sprintf(\"1941 7 1 12 0 0 %d\", d)); print d, t, strftime(\"%F %T %z %Z\", t) } }",
        "-899474400 1941-07-01 12:00:00 +0200 BDST\n-883573200 1942-01-01 12:00:00 +0100 BST\n-1 -899474400 1941-07-01 12:00:00 +0200 BDST\n0 -899467200 1941-07-01 14:00:00 +0200 BDST\n1 -899474400 1941-07-01 12:00:00 +0200 BDST\n",
    );
}

#[test]
fn mktime_london_posix_footer_after_the_last_transition() {
    // The London TZif table ends in 2037.  Later dates use the footer
    // rule GMT0BST,M3.5.0/1,M10.5.0.  Cover a summer date, a winter
    // date, the spring gap, and the repeated hour with DST -1/0/1.
    gawk_ok_tz(
        "Europe/London",
        "BEGIN {\n  print mktime(\"2040 7 1 12 0 0\"), strftime(\"%F %T %z %Z\", mktime(\"2040 7 1 12 0 0\"))\n  print mktime(\"2040 1 1 12 0 0\"), strftime(\"%F %T %z %Z\", mktime(\"2040 1 1 12 0 0\"))\n  for (h = 0; h <= 2; h++) { t = mktime(sprintf(\"2040 3 25 %d 30 0\", h)); print h, t, strftime(\"%F %T %z %Z\", t) }\n  for (d = -1; d <= 1; d++) { t = mktime(sprintf(\"2040 10 28 1 30 0 %d\", d)); print d, t, strftime(\"%F %T %z %Z\", t) }\n}",
        "2224753200 2040-07-01 12:00:00 +0100 BST\n2209032000 2040-01-01 12:00:00 +0000 GMT\n0 2216248200 2040-03-25 00:30:00 +0000 GMT\n1 2216251800 2040-03-25 02:30:00 +0100 BST\n2 2216251800 2040-03-25 02:30:00 +0100 BST\n-1 2234997000 2040-10-28 01:30:00 +0100 BST\n0 2235000600 2040-10-28 01:30:00 +0000 GMT\n1 2234997000 2040-10-28 01:30:00 +0100 BST\n",
    );
}

#[test]
fn mktime_explicit_dst_london_double_summer_1941_1945() {
    // gawk 5.2.1 / glibc: DST=0 during BDST uses GMT, two hours back.
    gawk_ok_tz(
        "Europe/London",
        "BEGIN {\n  for (y = 1941; y <= 1945; y++) {\n    for (d = 0; d <= 1; d++) {\n      t = mktime(sprintf(\"%d 7 1 12 0 0 %d\", y, d))\n      print y, d, t, strftime(\"%F %T %z %Z\", t)\n    }\n  }\n}",
        "1941 0 -899467200 1941-07-01 14:00:00 +0200 BDST\n1941 1 -899474400 1941-07-01 12:00:00 +0200 BDST\n1942 0 -867931200 1942-07-01 14:00:00 +0200 BDST\n1942 1 -867938400 1942-07-01 12:00:00 +0200 BDST\n1943 0 -836395200 1943-07-01 14:00:00 +0200 BDST\n1943 1 -836402400 1943-07-01 12:00:00 +0200 BDST\n1944 0 -804772800 1944-07-01 14:00:00 +0200 BDST\n1944 1 -804780000 1944-07-01 12:00:00 +0200 BDST\n1945 0 -773236800 1945-07-01 14:00:00 +0200 BDST\n1945 1 -773244000 1945-07-01 12:00:00 +0200 BDST\n",
    );
}

#[test]
fn mktime_explicit_dst_london_bst_all_year_1968_1971() {
    // 1968-02-18 to 1968-10-27 was BST with the daylight flag set.
    // From 1968-10-27 to 1971-10-31, BST was standard time (flag clear),
    // so both DST=0 and DST=1 keep the +01 offset.
    gawk_ok_tz(
        "Europe/London",
        "BEGIN {\n  split(\"1968 1 15 12 0 0|1968 6 1 12 0 0|1969 7 1 12 0 0|1970 1 1 0 0 0|1970 6 1 12 0 0|1971 1 1 12 0 0|1971 6 1 12 0 0|1971 10 31 12 0 0\", spec, \"|\")\n  for (i = 1; i <= 8; i++) {\n    for (d = 0; d <= 1; d++) {\n      t = mktime(spec[i] \" \" d)\n      print spec[i], d, t, strftime(\"%F %T %z %Z\", t)\n    }\n  }\n}",
        "1968 1 15 12 0 0 0 -61905600 1968-01-15 12:00:00 +0000 GMT\n1968 1 15 12 0 0 1 -61909200 1968-01-15 11:00:00 +0000 GMT\n1968 6 1 12 0 0 0 -49982400 1968-06-01 13:00:00 +0100 BST\n1968 6 1 12 0 0 1 -49986000 1968-06-01 12:00:00 +0100 BST\n1969 7 1 12 0 0 0 -15858000 1969-07-01 12:00:00 +0100 BST\n1969 7 1 12 0 0 1 -15858000 1969-07-01 12:00:00 +0100 BST\n1970 1 1 0 0 0 0 -3600 1970-01-01 00:00:00 +0100 BST\n1970 1 1 0 0 0 1 -3600 1970-01-01 00:00:00 +0100 BST\n1970 6 1 12 0 0 0 13086000 1970-06-01 12:00:00 +0100 BST\n1970 6 1 12 0 0 1 13086000 1970-06-01 12:00:00 +0100 BST\n1971 1 1 12 0 0 0 31575600 1971-01-01 12:00:00 +0100 BST\n1971 1 1 12 0 0 1 31575600 1971-01-01 12:00:00 +0100 BST\n1971 6 1 12 0 0 0 44622000 1971-06-01 12:00:00 +0100 BST\n1971 6 1 12 0 0 1 44622000 1971-06-01 12:00:00 +0100 BST\n1971 10 31 12 0 0 0 57758400 1971-10-31 12:00:00 +0000 GMT\n1971 10 31 12 0 0 1 57754800 1971-10-31 11:00:00 +0000 GMT\n",
    );
}

#[test]
fn mktime_explicit_dst_new_york_1945_war_time() {
    // 1945 New York stayed on Eastern War Time (-04, daylight flag set).
    // DST=0 uses EST, one hour later on the clock.
    gawk_ok_tz(
        "America/New_York",
        "BEGIN {\n  for (d = 0; d <= 1; d++) {\n    t = mktime(sprintf(\"1945 1 15 12 0 0 %d\", d)); print \"jan\", d, t, strftime(\"%F %T %z %Z\", t)\n    t = mktime(sprintf(\"1945 7 1 12 0 0 %d\", d)); print \"jul\", d, t, strftime(\"%F %T %z %Z\", t)\n  }\n  t = mktime(\"1945 9 30 12 0 0 0\"); print \"sep\", 0, t, strftime(\"%F %T %z %Z\", t)\n  t = mktime(\"1945 9 30 12 0 0 1\"); print \"sep\", 1, t, strftime(\"%F %T %z %Z\", t)\n}",
        "jan 0 -787647600 1945-01-15 13:00:00 -0400 EWT\njul 0 -773218800 1945-07-01 13:00:00 -0400 EWT\njan 1 -787651200 1945-01-15 12:00:00 -0400 EWT\njul 1 -773222400 1945-07-01 12:00:00 -0400 EWT\nsep 0 -765356400 1945-09-30 12:00:00 -0500 EST\nsep 1 -765360000 1945-09-30 11:00:00 -0500 EST\n",
    );
}

#[test]
fn mktime_explicit_dst_london_before_1847_uses_lmt() {
    // Before 1847-12-01 London used LMT (-00:01:15).  DST=0 keeps LMT.
    // DST=1 has no daylight period nearby, so glibc subtracts one hour.
    gawk_ok_tz(
        "Europe/London",
        "BEGIN {\n  for (d = 0; d <= 1; d++) {\n    t = mktime(sprintf(\"1840 1 1 12 0 0 %d\", d)); print 1840, d, t, strftime(\"%F %T %z %Z\", t)\n    t = mktime(sprintf(\"1846 6 1 12 0 0 %d\", d)); print 1846, d, t, strftime(\"%F %T %z %Z\", t)\n  }\n}",
        "1840 0 -4102401525 1840-01-01 12:00:00 -0001 LMT\n1846 0 -3899966325 1846-06-01 12:00:00 -0001 LMT\n1840 1 -4102405125 1840-01-01 11:00:00 -0001 LMT\n1846 1 -3899969925 1846-06-01 11:00:00 -0001 LMT\n",
    );
}

#[test]
fn mktime_london_1941_explicit_standard_time_matches_gawk() {
    // D10: odd mktime input follows gawk.  1941-07-01 noon in London was
    // BDST, so DST=0 has no exact fit.  gawk/glibc use GMT, not LMT.
    gawk_ok_tz(
        "Europe/London",
        "BEGIN { printf \"%d\\n\", mktime(\"1941 7 1 12 0 0 0\") }",
        "-899467200\n",
    );
}

#[test]
fn mktime_kathmandu_gap_explicit_dst_matches_gawk() {
    // Asia/Kathmandu jumped from +0530 to +0545 at 1986-01-01 00:00.
    // Neither side is daylight time.  First-call gawk/glibc:
    // DST -1 and 1 give 504901200; DST 0 fails and returns -1.
    gawk_ok_tz(
        "Asia/Kathmandu",
        "BEGIN { print mktime(\"1986 1 1 0 5 0 -1\"), mktime(\"1986 1 1 0 5 0 0\"), mktime(\"1986 1 1 0 5 0 1\") }",
        "504901200 -1 504901200\n",
    );
}

#[test]
fn review_dev_zero_tz_does_not_hang() {
    for walk in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_hawkr"));
        cmd.env("LC_ALL", "C")
            .env("TZ", "/dev/zero")
            .env("HAWKR_VM", if walk { "0" } else { "1" })
            .args(["--gawk", "BEGIN { print strftime(\"%Z\", 0) }"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("hawkr runs");
        let start = std::time::Instant::now();
        loop {
            if let Some(status) = child.try_wait().expect("wait") {
                assert!(status.success(), "TZ=/dev/zero failed");
                break;
            }
            if start.elapsed() > std::time::Duration::from_secs(5) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("TZ=/dev/zero hung");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
