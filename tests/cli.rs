//! End-to-end tests of the `lyst` binary. With stdout captured (not a
//! terminal), lyst behaves like `cat`, which makes it scriptable and testable.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

fn lyst() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_lyst"));
    // Keep the user's lesspipe setup out of the tests.
    for v in ["LESSOPEN", "LESSCLOSE", "LYST_OPEN", "LYST_CLOSE"] {
        c.env_remove(v);
    }
    // Keep the user's settings file out of the tests too.
    c.env(
        "LYST_CONFIG_DIR",
        std::env::temp_dir().join("lyst-cli-no-config-here"),
    );
    c
}

fn run(mut c: Command, stdin: &[u8]) -> Output {
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

/// A scratch directory unique to one test.
fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lyst-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn cat_mode_copies_files_byte_for_byte() {
    let d = scratch("cat");
    let bin: Vec<u8> = (0..=255).collect();
    std::fs::write(d.join("a.txt"), "first\n").unwrap();
    std::fs::write(d.join("b.bin"), &bin).unwrap();
    let mut c = lyst();
    c.arg(d.join("a.txt")).arg(d.join("b.bin"));
    let out = run(c, b"");
    assert!(out.status.success());
    let mut want = b"first\n".to_vec();
    want.extend(&bin);
    assert_eq!(out.stdout, want);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn stdin_is_read_with_no_args_or_dash() {
    let out = run(lyst(), b"piped\n");
    assert_eq!(out.stdout, b"piped\n");
    let mut c = lyst();
    c.arg("-");
    assert_eq!(run(c, b"dash\n").stdout, b"dash\n");
}

#[test]
fn missing_files_are_reported_but_others_still_print() {
    let d = scratch("missing");
    std::fs::write(d.join("ok.txt"), "ok\n").unwrap();
    let mut c = lyst();
    c.arg(d.join("nope.txt")).arg(d.join("ok.txt"));
    let out = run(c, b"");
    assert!(!out.status.success());
    assert_eq!(out.stdout, b"ok\n");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("nope.txt"), "stderr: {err}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn browser_refuses_to_run_without_a_terminal() {
    let d = scratch("browse");
    let mut c = lyst();
    c.arg(&d);
    let out = run(c, b"");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("needs a terminal"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn bad_arguments_are_rejected() {
    for args in [
        &["--tabs", "0"][..],
        &["--theme", "no-such-theme"],
        &["--encoding", "ebcdic"],
    ] {
        let mut c = lyst();
        c.args(args);
        let out = run(c, b"");
        assert_eq!(out.status.code(), Some(2), "args {args:?}");
    }
}

#[test]
fn info_flags() {
    for flag in ["--version", "-v", "-V"] {
        let mut c = lyst();
        c.arg(flag);
        let out = run(c, b"");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains(env!("CARGO_PKG_VERSION")),
            "{flag}"
        );
    }

    let mut c = lyst();
    c.arg("--list-themes");
    let themes = String::from_utf8(run(c, b"").stdout).unwrap();
    assert!(themes.lines().any(|t| t == "ansi"), "themes: {themes}");
}

#[cfg(unix)]
#[test]
fn preprocessor_output_replaces_file_contents() {
    let d = scratch("pre");
    let f = d.join("in.txt");
    std::fs::write(&f, "shout\n").unwrap();

    let mut c = lyst();
    c.env("LYST_OPEN", "|tr a-z A-Z < %s").arg(&f);
    assert_eq!(run(c, b"").stdout, b"SHOUT\n");

    // LYST_OPEN takes precedence over LESSOPEN.
    let mut c = lyst();
    c.env("LESSOPEN", "|echo less %s")
        .env("LYST_OPEN", "|echo lyst")
        .arg(&f);
    assert_eq!(run(c, b"").stdout, b"lyst\n");

    // --no-preprocess shows the original.
    let mut c = lyst();
    c.env("LYST_OPEN", "|tr a-z A-Z < %s")
        .arg("--no-preprocess")
        .arg(&f);
    assert_eq!(run(c, b"").stdout, b"shout\n");

    // A text file of 64 MB or more is shown as it is.
    let big = d.join("big.txt");
    let text = "shout\n".repeat((64 << 20) / 6 + 1);
    std::fs::write(&big, &text).unwrap();
    let mut c = lyst();
    c.env("LYST_OPEN", "|echo pre").arg(&big);
    assert!(
        run(c, b"").stdout == text.as_bytes(),
        "the big text file itself"
    );
    // A binary file that big still goes through the preprocessor.
    let bin = d.join("big.bin");
    std::fs::File::create(&bin)
        .unwrap()
        .set_len(64 << 20)
        .unwrap();
    let mut c = lyst();
    c.env("LYST_OPEN", "|echo pre").arg(&bin);
    assert_eq!(run(c, b"").stdout, b"pre\n");
    let _ = (std::fs::remove_file(&big), std::fs::remove_file(&bin));

    // Table files lyst lays out itself are read directly.
    let csv = d.join("t.csv");
    std::fs::write(&csv, "a,b\n").unwrap();
    let mut c = lyst();
    c.env("LYST_OPEN", "|echo reformatted %s").arg(&csv);
    assert_eq!(run(c, b"").stdout, b"a,b\n");

    // A preprocessor that only adds colors is ignored in favor of the file.
    let mut c = lyst();
    c.env(
        "LYST_OPEN",
        "|printf '\\033[32m'; cat %s; printf '\\033[0m'",
    )
    .arg(&f);
    assert_eq!(run(c, b"").stdout, b"shout\n");

    // lesspipe's "==> ..." tips are switched off.
    let mut c = lyst();
    c.env("LYST_OPEN", "|echo quiet=$LESSQUIET #%s").arg(&f);
    assert_eq!(run(c, b"").stdout, b"quiet=1\n");

    // The `|-` form also filters standard input.
    let mut c = lyst();
    c.env("LYST_OPEN", "|-tr a-z A-Z #%s");
    assert_eq!(run(c, b"quiet\n").stdout, b"QUIET\n");
    let _ = std::fs::remove_dir_all(&d);
}

fn gzip(b: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(b).unwrap();
    e.finish().unwrap()
}

/// One bgzip block holding `b`.
fn bgzf_block(b: &[u8]) -> Vec<u8> {
    let mut deflated = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    deflated.write_all(b).unwrap();
    let deflated = deflated.finish().unwrap();
    let mut v = vec![
        0x1f, 0x8b, 8, 4, 0, 0, 0, 0, 0, 0xff, 6, 0, b'B', b'C', 2, 0,
    ];
    v.extend_from_slice(&((deflated.len() + 25) as u16).to_le_bytes());
    v.extend_from_slice(&deflated);
    let mut crc = flate2::Crc::new();
    crc.update(b);
    v.extend_from_slice(&crc.sum().to_le_bytes());
    v.extend_from_slice(&(b.len() as u32).to_le_bytes());
    v
}

#[test]
fn compressed_files_are_decompressed() {
    let d = scratch("unpack");
    let text = b"#CHROM\tPOS\nchr1\t100\n";
    let gz = d.join("calls.vcf.gz");
    std::fs::write(&gz, gzip(text)).unwrap();
    let mut bz = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    bz.write_all(text).unwrap();
    let bz2 = d.join("calls.vcf.bz2");
    std::fs::write(&bz2, bz.finish().unwrap()).unwrap();
    let mut c = lyst();
    c.arg(&gz).arg(&bz2);
    let out = run(c, b"");
    assert_eq!(out.stdout, [&text[..], &text[..]].concat());
    assert!(out.stderr.is_empty());

    // bgzip, as tabix makes it: many blocks, read one at a time.
    let rows: Vec<u8> = (0..20_000)
        .flat_map(|i| format!("chr1\t{i}\n").into_bytes())
        .collect();
    let mut packed: Vec<u8> = rows.chunks(5000).flat_map(bgzf_block).collect();
    packed.extend_from_slice(&bgzf_block(b""));
    let bgz = d.join("rows.vcf.gz");
    std::fs::write(&bgz, packed).unwrap();
    let mut c = lyst();
    c.arg(&bgz);
    assert_eq!(run(c, b"").stdout, rows);

    // Compressed on standard input too.
    assert_eq!(run(lyst(), &gzip(text)).stdout, text);

    // Data cut short: what could be decompressed, and a warning.
    let big: Vec<u8> = (0..20_000)
        .flat_map(|i| format!("row {i}\n").into_bytes())
        .collect();
    let packed = gzip(&big);
    let cut = d.join("cut.txt.gz");
    std::fs::write(&cut, &packed[..packed.len() / 2]).unwrap();
    let mut c = lyst();
    c.arg(&cut);
    let out = run(c, b"");
    assert!(!out.stdout.is_empty() && big.starts_with(&out.stdout));
    assert!(String::from_utf8_lossy(&out.stderr).contains("damaged or cut short"));

    // A tar inside bzip2 is listed like any archive.
    let mut tar = tar::Builder::new(Vec::new());
    let mut h = tar::Header::new_ustar();
    h.set_size(text.len() as u64);
    h.set_mode(0o644);
    h.set_cksum();
    tar.append_data(&mut h, "inner/calls.vcf", &text[..])
        .unwrap();
    let mut bz = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    bz.write_all(&tar.into_inner().unwrap()).unwrap();
    let tbz = d.join("project.tar.bz2");
    std::fs::write(&tbz, bz.finish().unwrap()).unwrap();
    let mut c = lyst();
    c.arg(&tbz);
    let listing = String::from_utf8(run(c, b"").stdout).unwrap();
    assert!(listing.starts_with("# tar archive: 1 file"), "{listing}");
    assert!(listing.contains("inner/calls.vcf"), "{listing}");
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(unix)]
#[test]
fn decompression_comes_before_the_preprocessor_unless_the_contents_are_binary() {
    let d = scratch("unpack-pre");
    let text = d.join("notes.txt.gz");
    std::fs::write(&text, gzip(b"plain words\n")).unwrap();
    let mut c = lyst();
    c.env("LYST_OPEN", "|echo preprocessed #%s").arg(&text);
    assert_eq!(run(c, b"").stdout, b"plain words\n");

    // Something binary inside (a PDF, say): the preprocessor may know it.
    let bin: Vec<u8> = (0..=255).collect();
    let pdf = d.join("paper.pdf.gz");
    std::fs::write(&pdf, gzip(&bin)).unwrap();
    let mut c = lyst();
    c.env("LYST_OPEN", "|echo preprocessed #%s").arg(&pdf);
    assert_eq!(run(c, b"").stdout, b"preprocessed\n");
    // Without one, the decompressed bytes.
    let mut c = lyst();
    c.arg(&pdf);
    assert_eq!(run(c, b"").stdout, bin);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn bam_and_bcf_print_as_sam_and_vcf() {
    let mut c = lyst();
    c.arg("samples/reads.bam");
    let out = run(c, b"");
    let sam: Vec<u8> = std::fs::read("samples/reads.sam")
        .unwrap()
        .into_iter()
        .filter(|&b| b != b'\r')
        .collect();
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(sam).unwrap()
    );

    // The records come back as written; BCF stores floats in binary, so
    // AF=0.10 shows as 0.1, as bcftools shows it.
    let mut c = lyst();
    c.arg("samples/variants.bcf");
    let vcf = String::from_utf8(run(c, b"").stdout).unwrap();
    let af = |info: &str| -> String {
        let field = |kv: &str| match kv.strip_prefix("AF=") {
            Some(x) => format!("AF={}", x.parse::<f64>().unwrap()),
            None => kv.to_string(),
        };
        info.split(';').map(field).collect::<Vec<_>>().join(";")
    };
    let records = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("##"))
            .map(|l| {
                l.split('\t')
                    .enumerate()
                    .map(|(i, f)| if i == 7 { af(f) } else { f.to_string() })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let want = String::from_utf8(std::fs::read("samples/variants.vcf").unwrap())
        .unwrap()
        .replace('\r', "");
    assert_eq!(records(&vcf), records(&want));
    assert!(vcf.starts_with("##fileformat=VCFv4.2\n"));
}

#[test]
fn media_files_print_their_metadata() {
    let table = |f: &str| {
        let mut c = lyst();
        c.arg(f);
        String::from_utf8(run(c, b"").stdout).unwrap()
    };
    let photo = table("samples/photo.jpg");
    assert!(
        photo
            .starts_with("Section\tField\tValue\nFile\tFormat\tJPEG\nImage\tDimensions\t64 × 48\n"),
        "{photo}"
    );
    assert!(photo.contains("Exif\tExposureTime\t1/250\n"));
    assert!(photo.contains("GPS\tPosition\t35.904500, -79.046900 (123 m)\n"));
    let song = table("samples/tone.mp3");
    assert!(song.contains("ID3v2\tTrack title\tA440\n"), "{song}");
    assert!(song.contains("ID3v2\tPicture\tCover front, image/png, 16 × 16, "));
    assert!(table("samples/tone.flac").contains("Vorbis comments\tAlbum title\tTest Tones\n"));
    let clip = table("samples/clip.mov");
    assert!(clip.contains("Video\tDimensions\t64 × 48\n"), "{clip}");
    assert!(clip.contains("Video\tCreated\t2024-03-04 10:22:31 +00:00\n"));
}

#[cfg(unix)]
#[test]
fn the_settings_file_is_read_before_the_command_line() {
    let d = scratch("settings");
    let f = d.join("in.txt");
    std::fs::write(&f, "shout\n").unwrap();
    let with = |config: &str| {
        let cfg = d.join("cfg");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(cfg.join("config"), config).unwrap();
        let mut c = lyst();
        c.env("LYST_CONFIG_DIR", &cfg)
            .env("LYST_OPEN", "|tr a-z A-Z < %s");
        c
    };
    // A setting from the file applies...
    let mut c = with("# no preprocessing\n--no-preprocess\n");
    c.arg(&f);
    assert_eq!(run(c, b"").stdout, b"shout\n");
    // ...unless the command line says otherwise.
    let mut c = with("--no-preprocess\n");
    c.arg("--preprocess").arg(&f);
    assert_eq!(run(c, b"").stdout, b"SHOUT\n");
    // Options given twice: the last wins, so the command line overrides values too.
    let mut c = with("--tabs=4\n--no-preprocess\n");
    c.arg("--tabs").arg("2").arg(&f);
    assert!(run(c, b"").status.success());

    // Mistakes are blamed on the file, which --no-config skips.
    let mut c = with("--bogus\n");
    c.arg(&f);
    let out = run(c, b"");
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("cfg/config") && err.contains("--bogus") && err.contains("--no-config"),
        "{err}"
    );
    let mut c = with("notes.txt\n");
    c.arg(&f);
    assert!(
        String::from_utf8_lossy(&run(c, b"").stderr)
            .contains("only options belong in the settings file")
    );
    let mut c = with("--bogus\n");
    c.arg("--no-config").arg(&f);
    assert_eq!(run(c, b"").stdout, b"SHOUT\n");
    let _ = std::fs::remove_dir_all(&d);
}
