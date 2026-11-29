// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `files-probe` (S1): records what this app can see, then leaves a file in
//! each of its folders. The report goes to `/documents/report.txt`, where the
//! test root finds it through the user root.

use std::path::Path;

fn entries(dir: &str) -> String {
    let mut names: Vec<String> = match std::fs::read_dir(dir) {
        Ok(rd) => rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
        Err(e) => return format!("error:{}", e.kind()),
    };
    names.sort();
    names.join(",")
}

#[fuchsia::main(logging_tags = ["files-probe"])]
fn main() -> Result<(), std::io::Error> {
    let music_write = match std::fs::write("/media/Music/from-app.txt", "x") {
        Ok(()) => "allowed".to_string(),
        Err(e) => format!("refused:{}", e.kind()),
    };
    let report = [
        format!("data_before={}", entries("/data")),
        format!("documents_before={}", entries("/documents")),
        format!("music={}", entries("/media/Music")),
        format!("pictures={}", entries("/media/Pictures")),
        format!("music_write={music_write}"),
        format!("user_root_visible={}", Path::new("/user_root").exists()),
    ];
    std::fs::write("/data/mine.txt", "hidden")?;
    std::fs::write("/documents/mine.txt", "visible")?;
    std::fs::write("/documents/report.txt", report.join("\n"))
}
