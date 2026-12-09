use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::ffi::OsStrExt;
use std::sync::{Arc, atomic::AtomicBool};
use std::time::Duration;

use anyhow::{ensure, Result};
use sha2::{Digest, Sha256};
use serde_json::json;

use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    CopyFile2,
    COPY_FILE_FAIL_IF_EXISTS,
    COPYFILE2_EXTENDED_PARAMETERS,
    COPYFILE2_MESSAGE,
    COPYFILE2_MESSAGE_ACTION,
    COPYFILE2_PROGRESS_CONTINUE,
};

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

unsafe extern "system" fn progress(
    _: *const COPYFILE2_MESSAGE,
    _: *const core::ffi::c_void,
) -> COPYFILE2_MESSAGE_ACTION {
    COPYFILE2_PROGRESS_CONTINUE
}

fn sha256(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut hash = Sha256::new();

    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }

    Ok(format!("{:x}", hash.finalize()))
}

fn native(
    src: &Path,
    dst: &Path,
    hold: bool,
    callback: bool,
) -> Result<()> {

    let _held = if hold {
        Some(
            OpenOptions::new()
                .read(true)
                .share_mode(3)
                .open(src)?
        )
    } else {
        None
    };

    let s = wide(src);
    let d = wide(dst);

    let params = COPYFILE2_EXTENDED_PARAMETERS {
        dwSize: std::mem::size_of::<
            COPYFILE2_EXTENDED_PARAMETERS
        >() as u32,
        dwCopyFlags: COPY_FILE_FAIL_IF_EXISTS,
        pfCancel: std::ptr::null_mut(),
        pProgressRoutine: if callback {
            Some(progress)
        } else {
            None
        },
        pvCallbackContext: std::ptr::null_mut(),
    };

    unsafe {
        CopyFile2(
            PCWSTR(s.as_ptr()),
            PCWSTR(d.as_ptr()),
            Some(&params),
        )?;
    }

    Ok(())
}

fn main() -> Result<()> {
    rf_win::shell::ensure_com();

    let root = PathBuf::from(
        std::env::args_os().nth(1)
            .expect("Required: test directory")
    );

    let report = PathBuf::from(
        std::env::args_os().nth(2)
            .expect("Required: report path")
    );

    fs::create_dir(&root)?;

    let journal = root.join("journal");
    rf_win::fastcopy::set_journal_dir(journal.clone());

    let src = root.join("copy big.bin");

    // Match the original native 1 GiB benchmark fixture.
    let chunk: Vec<u8> = (0..(4u32 << 20))
        .map(|i| (i.wrapping_mul(2654435761) >> 24) as u8)
        .collect();

    let mut file = File::create_new(&src)?;

    for _ in 0..256 {
        file.write_all(&chunk)?;
    }

    file.sync_all()?;
    drop(file);

    let expected = sha256(&src)?;

    println!("SOURCE_SHA256={expected}");

    let variants = [
        "native",
        "hold",
        "callback",
        "hold_callback",
        "restexplorer",
        "windows_shell",
    ];

    let mut results = Vec::new();

    for round in 0..6 {
        for offset in 0..variants.len() {
            let index = (round + offset) % variants.len();
            let name = variants[index];

            let dest = root.join(
                format!("run-{round}-{name}")
            );

            fs::create_dir(&dest)?;

            let target = dest.join("copy big.bin");

            std::thread::sleep(
                Duration::from_millis(750)
            );

            let (result, cost) =
                rf_win::bench::measure_in_process(|| -> Result<()> {
                    match name {
                        "native" => native(&src, &target, false, false),
                        "hold" => native(&src, &target, true, false),
                        "callback" => native(&src, &target, false, true),
                        "hold_callback" => native(&src, &target, true, true),

                        "restexplorer" => {
                            let tracker = Arc::new(
                                rf_win::fileops::Tracker::new(
                                    Box::new(|_, _, _| {}),
                                    Arc::new(AtomicBool::new(false)),
                                )
                            );

                            ensure!(
                                rf_win::fastcopy::transfer(
                                    rf_win::fileops::Transfer::Copy,
                                    std::slice::from_ref(&src),
                                    &dest,
                                    tracker,
                                )?,
                                "Transfer did not complete"
                            );

                            Ok(())
                        }

                        "windows_shell" => {
                            rf_win::bench::shell_copy_quiet(
                                std::slice::from_ref(&src),
                                &dest,
                            )?;

                            Ok(())
                        }

                        _ => unreachable!(),
                    }
                });

            result?;

            let actual = sha256(&target)?;

            ensure!(
                actual == expected,
                "SHA256 verification failed"
            );

            println!(
                "ROUND={} TEST={} TIME={:.2}ms SHA256=PASS",
                round + 1,
                name,
                cost.ms
            );

            results.push(json!({
                "round": round + 1,
                "variant": name,
                "elapsed_ms": cost.ms,
                "cpu_ms": cost.cpu_ms,
                "extra_mb": cost.extra_mb,
                "sha256_verified": true
            }));

            fs::remove_file(&target)?;
            fs::remove_dir(&dest)?;
        }
    }

    let mut output = File::create_new(report)?;

    serde_json::to_writer_pretty(
        &mut output,
        &json!({
            "benchmark": "RestExplorer Copy Profile",
            "file_bytes": 1073741824u64,
            "rounds": 6,
            "source_sha256": expected,
            "results": results
        })
    )?;

    output.sync_all()?;

    fs::remove_file(src)?;
    fs::remove_dir(journal)?;
    fs::remove_dir(root)?;

    println!("PROFILE_COMPLETE=YES");

    Ok(())
}