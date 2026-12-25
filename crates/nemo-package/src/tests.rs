use std::{fs, io::Write, path::Path};

use crate::{
    CompressionProfile, PackageBuilder, PackageEncryption, PackageError, PackageHeader,
    PackageReader, PackageRecord, PackageScope, Producer, ReadLimits, WriteOptions,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn header() -> PackageHeader {
    PackageHeader {
        scope: PackageScope {
            kind: "course".to_owned(),
            root: "course/c1".to_owned(),
            label: Some("Anglais".to_owned()),
        },
        source_vault_id: "0190a1b2-0000-7000-8000-000000000001".to_owned(),
        producer: Producer { application: "nemo".to_owned(), version: "test".to_owned() },
        exclusions: vec!["credentials".to_owned()],
        origin_context: None,
    }
}

fn no_progress() -> impl FnMut(crate::PackageProgress) -> bool {
    |_| true
}

/// Package de référence : un cours, un document (texte et audio), un doublon de contenu.
fn sample(
    directory: &Path,
    profile: CompressionProfile,
) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    sample_with(directory, profile, None)
}

fn sample_with(
    directory: &Path,
    profile: CompressionProfile,
    encryption: Option<crate::PackageEncryption>,
) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let text = directory.join("notes.txt");
    fs::write(&text, "La comptabilité générale enregistre les flux. ".repeat(2_000))?;
    let audio = directory.join("lecture.mp3");
    fs::write(&audio, (0..50_000_u32).map(|value| (value % 251) as u8).collect::<Vec<_>>())?;
    let copy = directory.join("copie.txt");
    fs::copy(&text, &copy)?;

    let mut builder = PackageBuilder::new(header());
    builder.add_record(PackageRecord::new(
        "course",
        "c1",
        serde_json::json!({"name": "Anglais"}),
    ))?;
    let original = builder.add_file(&text, "original", Some("notes.txt"))?;
    let duplicate = builder.add_file(&copy, "original", Some("copie.txt"))?;
    assert_eq!(original.sha256, duplicate.sha256);
    let mut material =
        PackageRecord::new("material", "m1", serde_json::json!({"original_name": "notes.txt"}))
            .with_ref("course", "course", "c1");
    material.files.push(original);
    builder.add_record(material)?;
    let mut lecture = PackageRecord::new("material", "m2", serde_json::json!({}))
        .with_ref("course", "course", "c1");
    lecture.files.push(builder.add_file(&audio, "original", None)?);
    lecture.files.push(duplicate);
    builder.add_record(lecture)?;
    let mut transcript =
        PackageRecord::new("transcript_run", "r1", serde_json::json!({"engine": "x"}))
            .with_ref("material", "material", "m2");
    transcript.files.push(builder.add_bytes(
        b"{\"segments\":[]}".to_vec(),
        "transcript",
        Some("transcript.json"),
    ));
    builder.add_record(transcript)?;

    let output = directory.join("cours.nemo-pack");
    let mut progress = no_progress();
    let summary = builder.write(
        &output,
        WriteOptions { profile, overwrite: false, encryption: encryption.clone() },
        &mut progress,
    )?;
    assert_eq!(summary.manifest.blobs.len(), 3, "contenu identique stocké une seule fois");
    assert!(summary.compressed_bytes < summary.uncompressed_bytes);
    assert_eq!(summary.manifest.blobs.last().map(|blob| blob.precompressed), Some(true));
    Ok(output)
}

#[test]
fn withheld_file_requires_feature_11_and_does_not_add_a_blob() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut builder = PackageBuilder::new(header());
    builder.add_record(PackageRecord::new(
        "course",
        "c1",
        serde_json::json!({"name": "Anglais"}),
    ))?;
    let mut material =
        PackageRecord::new("material", "m1", serde_json::json!({"original_removed": true}))
            .with_ref("course", "course", "c1");
    material.files.push(builder.add_withheld_file(
        "original",
        &"a".repeat(64),
        12_345,
        Some("materials/notes.txt"),
    )?);
    builder.add_record(material)?;
    let output = directory.path().join("withheld.nemo-pack");
    let summary = builder.write(&output, WriteOptions::default(), &mut no_progress())?;
    assert_eq!(summary.manifest.format_version.minor, 1);
    assert_eq!(summary.manifest.required_features, vec!["withheld-files"]);
    assert!(summary.manifest.blobs.is_empty());
    let package = PackageReader::open(&output)?.verify(&mut |_| true)?;
    let original = package
        .records
        .iter()
        .find_map(|record| record.files.first())
        .ok_or("description de l'original retiré absente")?;
    assert!(original.withheld);
    assert_eq!(original.size, 12_345);
    Ok(())
}

#[test]
fn a_package_round_trips_through_verify_and_extract() -> TestResult {
    for profile in
        [CompressionProfile::Maximum, CompressionProfile::Balanced, CompressionProfile::Fast]
    {
        let directory = tempfile::tempdir()?;
        let path = sample(directory.path(), profile)?;
        let reader = PackageReader::open(&path)?;
        let manifest = reader.manifest()?;
        assert_eq!(manifest.scope.kind, "course");
        assert_eq!(manifest.record_count(), 4);

        let mut progress = no_progress();
        let verified = reader.verify(&mut progress)?;
        assert_eq!(verified.records.len(), 4);
        let (archive_sha, archive_size) = crate::sha256_file(&path)?;
        assert_eq!(verified.sha256, archive_sha);
        assert_eq!(verified.compressed_bytes, archive_size);

        let staging = directory.path().join("staging");
        fs::create_dir(&staging)?;
        let extracted = reader.extract(&staging, &mut progress)?;
        for blob in &extracted.package.manifest.blobs {
            let file = extracted.blob_path(&blob.sha256).ok_or("blob absent")?;
            assert_eq!(crate::sha256_file(&file)?, (blob.sha256.clone(), blob.size));
        }
        let reopened = crate::ExtractedPackage::reopen(&staging, &verified.sha256, archive_size)?;
        assert_eq!(reopened.package.records.len(), 4);
    }
    Ok(())
}

#[test]
fn maximum_profile_compresses_repetitive_text_strongly() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = sample(directory.path(), CompressionProfile::Maximum)?;
    let manifest = PackageReader::open(&path)?.manifest()?;
    let compressed = fs::metadata(&path)?.len();
    // 94 Ko de texte répétitif + 50 Ko d'octets peu compressibles.
    assert!(compressed < manifest.uncompressed_bytes() / 2, "{compressed}");
    Ok(())
}

#[test]
fn an_existing_output_is_kept_unless_overwrite_is_requested() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = sample(directory.path(), CompressionProfile::Fast)?;
    let before = fs::read(&path)?;
    let mut builder = PackageBuilder::new(header());
    builder.add_record(PackageRecord::new("course", "c1", serde_json::json!({})))?;
    let mut progress = no_progress();
    let refused = builder.write(&path, WriteOptions::default(), &mut progress);
    assert!(
        matches!(&refused, Err(PackageError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read(&path)?, before);
    Ok(())
}

#[test]
fn dangling_references_and_missing_roots_are_refused_before_writing() -> TestResult {
    let directory = tempfile::tempdir()?;
    let output = directory.path().join("x.nemo-pack");
    let mut builder = PackageBuilder::new(header());
    builder.add_record(PackageRecord::new("course", "c1", serde_json::json!({})))?;
    builder.add_record(
        PackageRecord::new("session", "s1", serde_json::json!({}))
            .with_ref("course", "course", "absent"),
    )?;
    let mut progress = no_progress();
    assert!(matches!(
        builder.write(&output, WriteOptions::default(), &mut progress),
        Err(PackageError::Integrity(_))
    ));
    assert!(!output.exists());

    let mut rootless = PackageBuilder::new(header());
    rootless.add_record(PackageRecord::new("session", "s1", serde_json::json!({})))?;
    assert!(rootless.write(&output, WriteOptions::default(), &mut progress).is_err());
    assert!(!output.exists());
    assert_eq!(fs::read_dir(directory.path())?.count(), 0, "aucun fichier temporaire laissé");
    Ok(())
}

#[test]
fn a_source_removed_before_writing_names_the_source_not_the_output() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("notes.txt");
    fs::write(&source, b"contenu")?;
    let mut builder = PackageBuilder::new(header());
    let mut course = PackageRecord::new("course", "c1", serde_json::json!({}));
    course.files.push(builder.add_file(&source, "original", None)?);
    builder.add_record(course)?;
    fs::remove_file(&source)?;
    let output = directory.path().join("x.nemo-pack");
    let result = builder.write(&output, WriteOptions::default(), &mut no_progress());
    match result {
        Err(PackageError::Source { path, error }) => {
            assert_eq!(path, source);
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        }
        other => return Err(format!("erreur de source attendue : {other:?}").into()),
    }
    assert!(!output.exists());
    Ok(())
}

#[test]
fn cancellation_leaves_no_partial_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let big = directory.path().join("big.bin");
    fs::write(&big, vec![7_u8; 20 << 20])?;
    let mut builder = PackageBuilder::new(header());
    let mut course = PackageRecord::new("course", "c1", serde_json::json!({}));
    course.files.push(builder.add_file(&big, "original", None)?);
    builder.add_record(course)?;
    let output = directory.path().join("x.nemo-pack");
    let mut calls = 0;
    let mut cancel = |_| {
        calls += 1;
        calls < 2
    };
    let result = builder.write(
        &output,
        WriteOptions { profile: CompressionProfile::Fast, ..WriteOptions::default() },
        &mut cancel,
    );
    assert!(matches!(result, Err(PackageError::Cancelled)));
    assert!(!output.exists());
    let leftovers: Vec<_> = fs::read_dir(directory.path())?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains("partial"))
        .collect();
    assert!(leftovers.is_empty());
    Ok(())
}

#[test]
fn the_next_export_removes_the_partial_left_by_a_killed_one_and_spares_a_live_one() -> TestResult {
    let directory = tempfile::tempdir()?;
    let dead = directory.path().join(".nemo-pack-0198aabbccddeeff0011223344556609.partial");
    fs::write(&dead, vec![1_u8; 4096])?;
    let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::OpenOptions::new().write(true).open(&dead)?.set_modified(long_ago)?;
    let live = nemo_fs::scratch::partial::PartialFile::create(directory.path(), "pack")?;
    fs::OpenOptions::new().write(true).open(live.path())?.set_modified(long_ago)?;
    let ordinary = directory.path().join("notes.partial");
    fs::write(&ordinary, b"a moi")?;
    fs::OpenOptions::new().write(true).open(&ordinary)?.set_modified(long_ago)?;

    let path = sample(directory.path(), CompressionProfile::Fast)?;

    assert!(path.exists());
    assert!(!dead.exists(), "le partiel d'un export tué est retiré");
    assert!(live.path().exists(), "le partiel d'un export vivant est gardé");
    assert!(ordinary.exists(), "un fichier qui n'est pas de Nemo n'est jamais touché");
    Ok(())
}

// --- Paquets malveillants ou abîmés -------------------------------------------------

/// Entrée brute d'une archive forgée : chemin, type et contenu.
type RawEntry<'a> = (&'a str, tar::EntryType, &'a [u8]);

/// Écrit une archive tar+zstd brute à partir d'entrées (chemin, type, contenu).
fn raw_package(path: &Path, entries: &[RawEntry<'_>]) -> TestResult {
    let encoder = zstd::stream::write::Encoder::new(fs::File::create(path)?, 3)?;
    let mut tar = tar::Builder::new(encoder);
    for (name, kind, bytes) in entries {
        let mut header = tar::Header::new_gnu();
        // `set_path` refuse `..` : on écrit le nom brut pour simuler un package forgé.
        let field = &mut header.as_old_mut().name;
        field.fill(0);
        field[..name.len()].copy_from_slice(name.as_bytes());
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(*kind);
        if *kind == tar::EntryType::Symlink {
            header.set_link_name("/etc/passwd")?;
            header.set_size(0);
        }
        header.set_cksum();
        tar.append(&header, if *kind == tar::EntryType::Symlink { &[][..] } else { *bytes })?;
    }
    tar.into_inner()?.finish()?.flush()?;
    Ok(())
}

/// Manifeste et enregistrement valides d'un package sans contenu.
fn minimal_parts() -> Result<(Vec<u8>, Vec<u8>), Box<dyn std::error::Error>> {
    let records =
        serde_json::to_vec(&vec![PackageRecord::new("course", "c1", serde_json::json!({}))])?;
    let manifest = serde_json::json!({
        "format_name": "nemo-package",
        "format_version": {"major": 1, "minor": 0},
        "package_id": "0190a1b2-0000-7000-8000-000000000002",
        "scope": {"kind": "course", "root": "course/c1"},
        "created_at": "2026-12-11T00:00:00Z",
        "created_by": {"application": "nemo", "version": "test"},
        "source_vault_id": "v",
        "compression": {"algorithm": "zstd", "profile": "fast", "level": 3},
        "record_sets": [{"entity_type": "course", "count": 1, "size": records.len(),
                          "sha256": crate::hash::sha256_bytes(&records)}],
        "blobs": []
    });
    Ok((serde_json::to_vec(&manifest)?, records))
}

fn verify(path: &Path) -> Result<crate::VerifiedPackage, PackageError> {
    let mut progress = no_progress();
    PackageReader::open(path)?.verify(&mut progress)
}

#[test]
fn a_minimal_forged_package_is_accepted_when_it_is_well_formed() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("ok.nemo-pack");
    let (manifest, records) = minimal_parts()?;
    raw_package(
        &path,
        &[
            ("manifest.json", tar::EntryType::Regular, &manifest),
            ("records/course.json", tar::EntryType::Regular, &records),
        ],
    )?;
    assert_eq!(verify(&path)?.records.len(), 1);
    Ok(())
}

#[test]
fn traversal_links_extra_entries_and_tampering_are_refused() -> TestResult {
    let directory = tempfile::tempdir()?;
    let (manifest, records) = minimal_parts()?;
    let mut tampered = records.clone();
    if let Some(byte) = tampered.iter_mut().find(|byte| **byte == b'c') {
        *byte = b'C';
    }
    let cases: Vec<(&str, Vec<RawEntry<'_>>)> = vec![
        (
            "traversal",
            vec![
                ("manifest.json", tar::EntryType::Regular, &manifest),
                ("records/course.json", tar::EntryType::Regular, &records),
                ("../evil.txt", tar::EntryType::Regular, b"x"),
            ],
        ),
        (
            "absolute",
            vec![
                ("manifest.json", tar::EntryType::Regular, &manifest),
                ("/tmp/evil.txt", tar::EntryType::Regular, b"x"),
            ],
        ),
        (
            "symlink",
            vec![
                ("manifest.json", tar::EntryType::Regular, &manifest),
                ("records/course.json", tar::EntryType::Symlink, b""),
            ],
        ),
        (
            "manifest-not-first",
            vec![
                ("records/course.json", tar::EntryType::Regular, &records),
                ("manifest.json", tar::EntryType::Regular, &manifest),
            ],
        ),
        (
            "tampered",
            vec![
                ("manifest.json", tar::EntryType::Regular, &manifest),
                ("records/course.json", tar::EntryType::Regular, &tampered),
            ],
        ),
        ("missing", vec![("manifest.json", tar::EntryType::Regular, &manifest)]),
        (
            "duplicate",
            vec![
                ("manifest.json", tar::EntryType::Regular, &manifest),
                ("records/course.json", tar::EntryType::Regular, &records),
                ("records/course.json", tar::EntryType::Regular, &records),
            ],
        ),
    ];
    for (name, entries) in cases {
        let path = directory.path().join(format!("{name}.nemo-pack"));
        raw_package(&path, &entries)?;
        assert!(verify(&path).is_err(), "{name} devait être refusé");
        let staging = directory.path().join(format!("{name}-staging"));
        fs::create_dir(&staging)?;
        let mut progress = no_progress();
        assert!(PackageReader::open(&path)?.extract(&staging, &mut progress).is_err());
        assert_eq!(fs::read_dir(&staging)?.count(), 0, "{name} : extraction nettoyée");
    }
    assert!(!directory.path().join("evil.txt").exists());
    Ok(())
}

#[test]
fn unknown_major_versions_features_and_limits_are_refused() -> TestResult {
    let directory = tempfile::tempdir()?;
    let (manifest, records) = minimal_parts()?;
    let mut value: serde_json::Value = serde_json::from_slice(&manifest)?;
    for (name, change) in [
        ("major", serde_json::json!({"format_version": {"major": 2, "minor": 0}})),
        ("feature", serde_json::json!({"required_features": ["encryption"]})),
        ("format", serde_json::json!({"format_name": "zip"})),
    ] {
        let mut altered = value.clone();
        for (key, field) in change.as_object().into_iter().flatten() {
            altered[key] = field.clone();
        }
        let path = directory.path().join(format!("{name}.nemo-pack"));
        raw_package(
            &path,
            &[
                ("manifest.json", tar::EntryType::Regular, &serde_json::to_vec(&altered)?),
                ("records/course.json", tar::EntryType::Regular, &records),
            ],
        )?;
        assert!(verify(&path).is_err(), "{name}");
    }
    // Un champ inconnu d'une version mineure future est ignoré.
    value["future_optional_field"] = serde_json::json!(true);
    value["format_version"]["minor"] = serde_json::json!(9);
    let path = directory.path().join("minor.nemo-pack");
    raw_package(
        &path,
        &[
            ("manifest.json", tar::EntryType::Regular, &serde_json::to_vec(&value)?),
            ("records/course.json", tar::EntryType::Regular, &records),
        ],
    )?;
    assert!(verify(&path).is_ok());

    let limits = ReadLimits { max_total_bytes: 4, ..ReadLimits::default() };
    let mut progress = no_progress();
    assert!(matches!(
        PackageReader::with_limits(&path, limits)?.verify(&mut progress),
        Err(PackageError::Limit(_))
    ));
    Ok(())
}

#[test]
fn a_corrupted_archive_is_refused() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = sample(directory.path(), CompressionProfile::Fast)?;
    let mut bytes = fs::read(&path)?;
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0xff;
    fs::write(&path, &bytes)?;
    assert!(verify(&path).is_err());
    fs::write(&path, b"pas une archive")?;
    assert!(PackageReader::open(&path)?.manifest().is_err());
    Ok(())
}

fn secret(value: &str) -> crate::SecretString {
    crate::SecretString::from(value.to_owned())
}

#[test]
fn an_encrypted_package_needs_its_passphrase_and_detects_tampering() -> TestResult {
    let directory = tempfile::tempdir()?;
    let encryption =
        PackageEncryption { passphrase: secret("cheval agrafe correct"), work_factor: Some(10) };
    let path = sample_with(directory.path(), CompressionProfile::Fast, Some(encryption))?;
    assert!(crate::is_encrypted(&path)?);
    assert!(fs::read(&path)?.starts_with(b"age-encryption.org/v1\n"));

    let reader = PackageReader::open(&path)?;
    assert!(matches!(reader.manifest(), Err(PackageError::PassphraseRequired)));
    let wrong = PackageReader::open(&path)?.with_passphrase(Some(secret("mauvaise")));
    assert!(matches!(wrong.manifest(), Err(PackageError::WrongPassphrase)));

    let reader = PackageReader::open(&path)?.with_passphrase(Some(secret("cheval agrafe correct")));
    assert_eq!(reader.manifest()?.scope.kind, "course");
    let verified = reader.verify(&mut no_progress())?;
    assert_eq!(verified.sha256, crate::sha256_file(&path)?.0);
    let staging = directory.path().join("staging");
    fs::create_dir(&staging)?;
    let extracted = reader.extract(&staging, &mut no_progress())?;
    assert_eq!(extracted.package.records.len(), 4);

    // Un octet modifié au milieu du contenu chiffré : lecture refusée.
    let mut bytes = fs::read(&path)?;
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x01;
    let tampered = directory.path().join("altere.nemo-pack");
    fs::write(&tampered, &bytes)?;
    let reader =
        PackageReader::open(&tampered)?.with_passphrase(Some(secret("cheval agrafe correct")));
    assert!(matches!(
        reader.verify(&mut no_progress()),
        Err(PackageError::Integrity(_) | PackageError::Invalid(_))
    ));
    // Tronqué avant la fin : la dernière tranche authentifiée manque.
    let truncated = directory.path().join("tronque.nemo-pack");
    fs::write(&truncated, &fs::read(&path)?[..bytes.len() - 20])?;
    let reader =
        PackageReader::open(&truncated)?.with_passphrase(Some(secret("cheval agrafe correct")));
    assert!(reader.verify(&mut no_progress()).is_err());
    Ok(())
}

#[test]
fn check_codes_are_short_stable_and_tolerant_when_typed() {
    let sha = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    let code = crate::check_code(sha);
    assert_eq!(code.len(), 19);
    assert_eq!(code.matches('-').count(), 3);
    assert_eq!(code, crate::check_code(sha));
    assert!(crate::check_code_matches(&code, &code.to_lowercase().replace('-', " ")));
    assert!(crate::check_code_matches(&code, &code.replace('0', "O")));
    let other =
        crate::check_code("10112233445566778899aabbccddeeff00112233445566778899aabbccddeeff");
    assert_ne!(code, other);
    assert!(!crate::check_code_matches(&code, &other));
    assert!(!crate::check_code_matches(&code, ""));
}

#[test]
fn a_pasted_check_code_is_accepted_whatever_its_dashes_spaces_and_invisible_marks() {
    let code =
        crate::check_code("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff");
    let groups: Vec<&str> = code.split('-').collect();
    for dash in ['\u{2010}', '\u{2011}', '\u{2013}', '\u{2014}', '\u{2212}', '\u{ff0d}'] {
        assert!(crate::check_code_matches(&code, &groups.join(&dash.to_string())), "{dash:?}");
    }
    assert!(crate::check_code_matches(&code, &format!("{code}\u{200b}")));
    assert!(crate::check_code_matches(&code, &groups.join("\u{a0}")));
    assert!(crate::check_code_matches(&code, &format!("\u{202a}{code}\u{202c}")));
    assert!(crate::check_code_matches(&code, &format!("{}\u{ad}{}", &code[..4], &code[4..])));
    let fullwidth: String = code
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                char::from_u32(0xff00 + u32::from(c) - 0x20).unwrap_or(c)
            } else {
                c
            }
        })
        .collect();
    assert!(crate::check_code_matches(&code, &fullwidth), "{fullwidth}");
    let other =
        crate::check_code("10112233445566778899aabbccddeeff00112233445566778899aabbccddeeff");
    assert!(!crate::check_code_matches(&code, &other.replace('-', "\u{2011}")));
}

#[test]
fn a_displayed_code_shows_every_character_outside_ascii() {
    assert_eq!(crate::displayable_code("AB\u{2011}CD \u{200b}"), "AB\\u{2011}CD \\u{200B}");
}

#[test]
fn record_data_must_be_a_flat_object_of_scalars() -> TestResult {
    let parse = |data: &str| {
        serde_json::from_str::<PackageRecord>(&format!(
            r#"{{"id":"course/c1","entity_type":"course","origin_id":"c1"{data}}}"#
        ))
    };
    let flat =
        parse(r#","data":{"name":"Anglais","credits":3,"ratio":0.5,"active":true,"end":null}"#)?;
    assert_eq!(flat.data["credits"], serde_json::json!(3));
    assert_eq!(flat.data["end"], serde_json::Value::Null);
    assert!(parse("")?.data.is_null());
    assert!(parse(r#","data":null"#)?.data.is_null());
    assert!(parse(r#","data":{"bloat":[0,0,0,0]}"#).is_err());
    assert!(parse(r#","data":{"nested":{"a":1}}"#).is_err());
    assert!(parse(r#","data":[1,2]"#).is_err());

    // L'écriture applique la même règle : un package illisible n'est jamais produit.
    let directory = tempfile::tempdir()?;
    let mut builder = PackageBuilder::new(header());
    builder.add_record(PackageRecord::new(
        "course",
        "c1",
        serde_json::json!({"nested": {"a": 1}}),
    ))?;
    let mut progress = no_progress();
    assert!(matches!(
        builder.write(
            &directory.path().join("p.nemo-pack"),
            WriteOptions::default(),
            &mut progress
        ),
        Err(PackageError::Invalid(_))
    ));
    Ok(())
}

#[test]
fn records_are_read_without_the_contents_that_follow() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = sample(directory.path(), CompressionProfile::Fast)?;
    let reader = PackageReader::open(&path)?;
    let mut progress = no_progress();
    let verified = reader.verify(&mut progress)?;
    let (manifest, records) = reader.records()?;
    assert_eq!(manifest, verified.manifest);
    assert_eq!(records, verified.records);

    // Fin d'archive altérée : la lecture des enregistrements s'arrête avant elle.
    let mut bytes = fs::read(&path)?;
    let length = bytes.len();
    for byte in bytes.iter_mut().skip(length.saturating_sub(64)) {
        *byte ^= 0xA5;
    }
    let damaged = directory.path().join("abime.nemo-pack");
    fs::write(&damaged, &bytes)?;
    let damaged_reader = PackageReader::open(&damaged)?;
    assert_eq!(damaged_reader.records()?.1, verified.records);
    assert!(damaged_reader.verify(&mut progress).is_err());
    Ok(())
}

#[test]
fn a_selected_extraction_writes_only_the_chosen_contents_but_verifies_all() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = sample(directory.path(), CompressionProfile::Fast)?;
    let reader = PackageReader::open(&path)?;
    let staging = directory.path().join("staging");
    fs::create_dir(&staging)?;
    let mut progress = no_progress();
    let mut select = |_: &crate::PackageManifest, records: &[PackageRecord]| {
        Ok(records
            .iter()
            .filter(|record| record.id == "material/m1")
            .flat_map(|record| record.files.iter().map(|file| file.sha256.clone()))
            .collect::<std::collections::BTreeSet<_>>())
    };
    let extracted = reader.extract_selected(&staging, &mut select, &mut progress)?;
    let kept = extracted
        .package
        .records
        .iter()
        .find(|record| record.id == "material/m1")
        .and_then(|record| record.files.first())
        .ok_or("fichier absent")?;
    for blob in &extracted.package.manifest.blobs {
        let file = extracted.blob_path(&blob.sha256).ok_or("blob absent")?;
        assert_eq!(file.exists(), blob.sha256 == kept.sha256, "{}", blob.sha256);
    }
    Ok(())
}

#[test]
fn unreadable_plain_packages_get_distinct_french_messages() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = sample(directory.path(), CompressionProfile::Balanced)?;
    let bytes = fs::read(&path)?;
    let message = |bytes: &[u8]| -> Result<String, Box<dyn std::error::Error>> {
        let file = directory.path().join("candidat.nemo-pack");
        fs::write(&file, bytes)?;
        let error = PackageReader::open(&file)?
            .verify(&mut no_progress())
            .err()
            .ok_or("la vérification aurait dû échouer")?;
        Ok(error.to_string())
    };

    let empty = message(b"")?;
    assert!(empty.contains("vide"), "{empty}");
    let text = message(b"ceci est un simple texte, pas un package")?;
    assert!(text.contains("n'est pas un package Nemo"), "{text}");
    let zip = message(b"PK\x03\x04 pas du tout du zstd")?;
    assert!(zip.contains("n'est pas un package Nemo"), "{zip}");

    let mut flipped = bytes.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 0x01;
    let altered = message(&flipped)?;
    assert!(altered.contains("altéré"), "{altered}");

    let incomplete = message(&bytes[..bytes.len() - 10])?;
    assert!(incomplete.contains("incomplet") || incomplete.contains("altéré"), "{incomplete}");
    for text in [&empty, &text, &zip, &altered, &incomplete] {
        assert!(!text.contains("frame") && !text.contains("checksum"), "{text}");
        assert!(!text.contains("tronqué ("), "{text}");
    }
    Ok(())
}
