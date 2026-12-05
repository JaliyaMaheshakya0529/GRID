use roxmltree::{Document, Node};
use std::{
    fs::File,
    io::{Read, Seek},
    path::Path,
};

pub(super) fn office_format(extension: &str) -> bool {
    matches!(
        extension,
        "docx"
            | "docm"
            | "dotx"
            | "dotm"
            | "xlsx"
            | "xlsm"
            | "xlsb"
            | "xltx"
            | "xltm"
            | "xlam"
            | "pptx"
            | "pptm"
            | "potx"
            | "potm"
            | "ppsx"
            | "ppsm"
            | "vsdx"
            | "vsdm"
            | "vssx"
            | "vssm"
            | "vstx"
            | "vstm"
            | "xps"
            | "oxps"
    )
}

pub(super) fn package_excerpt<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    extension: &str,
) -> Option<String> {
    match extension {
        "docx" | "docm" | "dotx" | "dotm" => {
            let xml = part(archive, "word/document.xml")?;
            let document = parse(&xml)?;
            let body = document
                .descendants()
                .find(|node| node.has_tag_name("body"))?;
            summary(
                "Word",
                body.descendants()
                    .filter(|node| node.has_tag_name("p"))
                    .map(|node| text_runs(node, "t")),
            )
        }
        "xlsx" | "xlsm" | "xltx" | "xltm" | "xlam" => worksheet(archive, false),
        "pptx" | "pptm" | "potx" | "potm" | "ppsx" | "ppsm" => {
            let first = first_slide(archive);
            let xml = part(archive, &first)?;
            let document = parse(&xml)?;
            summary(
                "PowerPoint - first slide",
                document
                    .descendants()
                    .filter(|node| node.has_tag_name("p"))
                    .map(|node| text_runs(node, "t")),
            )
        }
        "vsdx" | "vsdm" | "vssx" | "vssm" | "vstx" | "vstm" => {
            let name = archive
                .file_names()
                .find(|name| {
                    name.starts_with("visio/pages/page")
                        && name.ends_with(".xml")
                        && !name.ends_with("pages.xml")
                })?
                .to_owned();
            let xml = part(archive, &name)?;
            let document = parse(&xml)?;
            summary(
                "Visio",
                document
                    .descendants()
                    .filter(|node| node.has_tag_name("Text"))
                    .map(descendant_text),
            )
        }
        "xps" | "oxps" => {
            let name = archive
                .file_names()
                .find(|name| name.ends_with(".fpage"))?
                .to_owned();
            let xml = part(archive, &name)?;
            let document = parse(&xml)?;
            summary(
                "XPS - first page",
                document
                    .descendants()
                    .filter_map(|node| node.attribute("UnicodeString"))
                    .map(str::to_owned),
            )
        }
        "idml" => {
            let names: Vec<_> = archive
                .file_names()
                .filter(|name| name.starts_with("Stories/") && name.ends_with(".xml"))
                .take(4)
                .map(str::to_owned)
                .collect();
            for name in names {
                if let Some(xml) = part(archive, &name)
                    && let Some(document) = parse(&xml)
                    && let Some(excerpt) = summary(
                        "InDesign",
                        document
                            .descendants()
                            .filter(|node| node.has_tag_name("Content"))
                            .map(descendant_text),
                    )
                {
                    return Some(excerpt);
                }
            }
            None
        }
        _ => None,
    }
}

pub(super) fn first_slide<R: Read + Seek>(archive: &mut zip::ZipArchive<R>) -> String {
    part(archive, "ppt/presentation.xml")
        .as_deref()
        .and_then(parse)
        .and_then(|document| {
            let node = document
                .descendants()
                .find(|node| node.has_tag_name("sldId"))?;
            related_part(archive, "ppt", "presentation.xml", relation(node)?)
        })
        .unwrap_or_else(|| "ppt/slides/slide1.xml".into())
}

pub(super) fn first_sheet<R: Read + Seek>(archive: &mut zip::ZipArchive<R>) -> (String, String) {
    let workbook = part(archive, "xl/workbook.xml").as_deref().and_then(|xml| {
        let document = parse(xml)?;
        let sheet = document.descendants().find(|node| {
            node.has_tag_name("sheet")
                && !matches!(node.attribute("state"), Some("hidden" | "veryHidden"))
        })?;
        Some((
            sheet.attribute("name").unwrap_or("First sheet").to_owned(),
            relation(sheet).and_then(|id| related_part(archive, "xl", "workbook.xml", id)),
        ))
    });
    let (name, part_name) = workbook.unwrap_or_else(|| ("First sheet".into(), None));
    (
        name,
        part_name.unwrap_or_else(|| "xl/worksheets/sheet1.xml".into()),
    )
}

pub(super) fn worksheet<R: Read + Seek>(archive: &mut zip::ZipArchive<R>, for_naming: bool) -> Option<String> {
    let (name, part_name) = first_sheet(archive);
    let xml = part(archive, &part_name)?;
    let document = parse(&xml)?;
    let strings = part(archive, "xl/sharedStrings.xml");
    let strings_doc = strings.as_deref().and_then(parse);
    let shared: Vec<_> = strings_doc
        .iter()
        .flat_map(|doc| {
            doc.root_element()
                .children()
                .filter(|node| node.has_tag_name("si"))
        })
        .collect();
    let rows = document
        .descendants()
        .filter(|node| node.has_tag_name("row"))
        .map(|row| {
            row.children()
                .filter(|node| node.has_tag_name("c"))
                .take(if for_naming { 12 } else { 4 })
                .map(|cell| {
                    cell_value(cell, &shared)
                        .trim()
                        .chars()
                        .take(if for_naming { 120 } else { 7 })
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join(if for_naming { " " } else { " | " })
        });
    if for_naming {
        let text = rows.filter(|row| !row.trim().is_empty()).take(16).collect::<Vec<_>>().join("\n");
        return (!text.is_empty()).then_some(text);
    }
    summary(
        &format!("Excel - {name}"),
        rows.filter(|row| row.chars().any(|c| c != '|' && !c.is_whitespace())),
    )
}

pub(super) fn cell_value(cell: Node<'_, '_>, shared: &[Node<'_, '_>]) -> String {
    let value = cell
        .children()
        .find(|node| node.has_tag_name("v"))
        .and_then(|node| node.text())
        .unwrap_or("");
    match cell.attribute("t") {
        Some("s") => value
            .parse::<usize>()
            .ok()
            .and_then(|index| shared.get(index))
            .map(|&node| text_runs(node, "t"))
            .unwrap_or_default(),
        Some("inlineStr") => text_runs(cell, "t"),
        Some("b") if value == "1" => "TRUE".into(),
        Some("b") => "FALSE".into(),
        _ => value.to_owned(),
    }
}

fn relation<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| attribute.name() == "id" && attribute.namespace().is_some())
        .map(|attribute| attribute.value())
}

pub(super) fn related_part<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    directory: &str,
    part_name: &str,
    id: &str,
) -> Option<String> {
    relationship_part(archive, directory, part_name, |node| {
        node.attribute("Id") == Some(id)
    })
}

pub(super) fn related_part_of_type<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    source: &str,
    kind: &str,
) -> Option<String> {
    let (directory, name) = source.rsplit_once('/')?;
    relationship_part(archive, directory, name, |node| {
        node.attribute("Type")
            .and_then(|kind| kind.rsplit('/').next())
            == Some(kind)
    })
}

fn relationship_part<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    directory: &str,
    part_name: &str,
    matching: impl Fn(Node<'_, '_>) -> bool,
) -> Option<String> {
    let xml = part(archive, &format!("{directory}/_rels/{part_name}.rels"))?;
    let document = parse(&xml)?;
    let relationship = document.root_element().children().find(|node| {
        node.has_tag_name("Relationship")
            && node.attribute("TargetMode") != Some("External")
            && matching(*node)
    })?;
    let target = relationship.attribute("Target")?;
    let mut components = if target.starts_with('/') {
        Vec::new()
    } else {
        vec![directory]
    };
    for component in target.trim_start_matches('/').split('/') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop()?;
            }
            value => components.push(value),
        }
    }
    Some(components.join("/"))
}

fn descendant_text(node: Node<'_, '_>) -> String {
    node.descendants()
        .filter(|node| node.is_text())
        .filter_map(|node| node.text())
        .collect()
}

fn text_runs(node: Node<'_, '_>, tag: &str) -> String {
    node.descendants()
        .filter(|node| node.has_tag_name(tag))
        .filter_map(|node| node.text())
        .collect()
}

pub(super) fn part<R: Read + Seek>(archive: &mut zip::ZipArchive<R>, name: &str) -> Option<String> {
    read_xml(archive.by_name(name).ok()?)
}

fn read_xml(reader: impl Read) -> Option<String> {
    const LIMIT: u64 = 4 << 20;
    let mut bytes = Vec::new();
    reader.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes[0] == 0xff;
        return String::from_utf16(
            &bytes[2..]
                .chunks_exact(2)
                .map(|pair| {
                    let word = [pair[0], pair[1]];
                    if little {
                        u16::from_le_bytes(word)
                    } else {
                        u16::from_be_bytes(word)
                    }
                })
                .collect::<Vec<_>>(),
        )
        .ok();
    }
    String::from_utf8(bytes).ok()
}

pub(super) fn parse(xml: &str) -> Option<Document<'_>> {
    Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 200_000,
            ..Default::default()
        },
    )
    .ok()
}

pub(super) fn adobe_preview(path: &Path, extension: &str) -> Option<image::DynamicImage> {
    match extension {
        "aepx" | "prproj" | "xmp" => {}
        "lrcat" => return lightroom_catalog(path).map(|text| super::preview::page(&text)),
        _ => return None,
    }
    let mut file = File::open(path).ok()?;
    let mut magic = [0; 2];
    file.read_exact(&mut magic).ok()?;
    file.rewind().ok()?;
    let xml = if magic == [0x1f, 0x8b] {
        read_xml(flate2::read::GzDecoder::new(file))?
    } else {
        read_xml(file)?
    };
    let document = parse(&xml)?;
    if extension == "xmp" {
        use base64::Engine;
        for node in document
            .descendants()
            .filter(|node| node.has_tag_name(("http://ns.adobe.com/xap/1.0/g/img/", "image")))
        {
            if let Some(encoded) = node.text() {
                let encoded: String = encoded
                    .chars()
                    .filter(|value| !value.is_ascii_whitespace())
                    .collect();
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded)
                    && let Some(image) =
                        super::preview::decode_embedded(&bytes, Some(image::ImageFormat::Jpeg))
                {
                    return Some(image);
                }
            }
        }
        return summary(
            "XMP metadata",
            document
                .descendants()
                .filter(|node| node.is_element() && !node.has_tag_name("image"))
                .filter_map(|node| {
                    let text = node
                        .children()
                        .find(|child| child.is_text())?
                        .text()?
                        .trim();
                    (!text.is_empty()).then(|| format!("{}: {text}", node.tag_name().name()))
                }),
        )
        .map(|text| super::preview::page(&text));
    }
    let title = if extension == "aepx" {
        "After Effects project"
    } else {
        "Premiere Pro project"
    };
    let mut seen = std::collections::HashSet::new();
    summary(
        title,
        document
            .descendants()
            .filter(|node| {
                node.has_tag_name("Name")
                    || node.has_tag_name("Title")
                    || node.has_tag_name("string")
            })
            .filter_map(|node| node.text())
            .map(str::trim)
            .filter(|value| value.chars().any(char::is_alphabetic) && seen.insert(*value))
            .map(str::to_owned),
    )
    .map(|text| super::preview::page(&text))
}

fn lightroom_catalog(path: &Path) -> Option<String> {
    summary(
        "Lightroom catalog - files",
        windows_sqlite::catalog_files(path)?,
    )
}

mod windows_sqlite {
    use std::{
        ffi::{CStr, CString, c_char, c_int, c_void},
        path::Path,
        ptr,
        time::{Duration, Instant},
    };

    type RowCallback =
        unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int;
    const SQLITE_OPEN_READONLY: c_int = 1;

    #[link(name = "winsqlite3", kind = "raw-dylib")]
    unsafe extern "C" {
        fn sqlite3_open_v2(
            path: *const c_char,
            db: *mut *mut c_void,
            flags: c_int,
            vfs: *const c_char,
        ) -> c_int;
        fn sqlite3_close(db: *mut c_void) -> c_int;
        fn sqlite3_exec(
            db: *mut c_void,
            sql: *const c_char,
            callback: Option<RowCallback>,
            state: *mut c_void,
            error: *mut *mut c_char,
        ) -> c_int;
        fn sqlite3_progress_handler(
            db: *mut c_void,
            instructions: c_int,
            callback: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
            state: *mut c_void,
        );
    }

    struct Database(*mut c_void);

    impl Database {
        fn open(path: &Path, flags: c_int) -> Option<Self> {
            let path = CString::new(path.to_str()?).ok()?;
            let mut handle = ptr::null_mut();
            // SQLite sets the handle even for some failed opens. Always release it when non-null.
            let result = unsafe { sqlite3_open_v2(path.as_ptr(), &mut handle, flags, ptr::null()) };
            let database = Self(handle);
            (result == 0).then_some(database)
        }

        fn exec(&self, sql: &CStr, callback: Option<RowCallback>, state: *mut c_void) -> bool {
            unsafe { sqlite3_exec(self.0, sql.as_ptr(), callback, state, ptr::null_mut()) == 0 }
        }
    }

    impl Drop for Database {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { sqlite3_close(self.0) };
            }
        }
    }

    pub(super) fn catalog_files(path: &Path) -> Option<Vec<String>> {
        unsafe extern "C" fn expired(state: *mut c_void) -> c_int {
            let start = unsafe { &*state.cast::<Instant>() };
            i32::from(start.elapsed() > Duration::from_millis(250))
        }
        unsafe extern "C" fn push_row(
            state: *mut c_void,
            count: c_int,
            values: *mut *mut c_char,
            _: *mut *mut c_char,
        ) -> c_int {
            if count == 1 && !values.is_null() {
                let value = unsafe { *values };
                if !value.is_null() {
                    let names = unsafe { &mut *state.cast::<Vec<String>>() };
                    names.push(
                        unsafe { CStr::from_ptr(value) }
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
            0
        }

        let mut start = Instant::now();
        let database = Database::open(path, SQLITE_OPEN_READONLY)?;
        // Both callback values outlive the synchronous calls. The connection closes before start.
        unsafe {
            sqlite3_progress_handler(
                database.0,
                1000,
                Some(expired),
                (&mut start as *mut Instant).cast(),
            )
        };
        if !database.exec(
            c"PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA cache_size=-1024;",
            None,
            ptr::null_mut(),
        ) {
            return None;
        }
        let mut names: Vec<String> = Vec::new();
        database.exec(c"SELECT substr(baseName,1,56) || CASE WHEN extension IS NULL OR extension = '' THEN '' ELSE '.' || substr(extension,1,12) END FROM AgLibraryFile WHERE baseName <> '' LIMIT 6", Some(push_row), (&mut names as *mut Vec<String>).cast())
            .then_some(names)
    }

    #[cfg(test)]
    pub(super) fn create_catalog_fixture(path: &Path) {
        let database = Database::open(path, 2 | 4).unwrap();
        assert!(database.exec(c"CREATE TABLE AgLibraryFile(baseName TEXT, extension TEXT); INSERT INTO AgLibraryFile VALUES ('Portrait','dng');", None, ptr::null_mut()));
    }
}

pub(super) fn access_excerpt(path: &Path) -> Option<String> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let powershell = std::path::PathBuf::from(std::env::var_os("WINDIR")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let script = r#"
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        foreach ($provider in @('Microsoft.ACE.OLEDB.16.0', 'Microsoft.ACE.OLEDB.12.0')) {
            $builder = [System.Data.OleDb.OleDbConnectionStringBuilder]::new()
            $builder.Provider = $provider
            $builder['Data Source'] = $env:GRID_ACCESS_PREVIEW_PATH
            $builder['Mode'] = 'Read'
            $connection = [System.Data.OleDb.OleDbConnection]::new($builder.ConnectionString)
            try {
                $connection.Open()
                $tables = $connection.GetOleDbSchemaTable([System.Data.OleDb.OleDbSchemaGuid]::Tables, @($null, $null, $null, 'TABLE'))
                $tables.Rows | Select-Object -First 6 | ForEach-Object {
                    $name = [string]$_['TABLE_NAME']
                    [Console]::WriteLine($name.Substring(0, [Math]::Min($name.Length, 32)))
                }
                break
            } catch {
                continue
            } finally {
                $connection.Dispose()
            }
        }
    "#;
    let mut child = Command::new(powershell)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("GRID_ACCESS_PREVIEW_PATH", path)
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let mut names = String::new();
                child
                    .stdout
                    .take()?
                    .take(2048)
                    .read_to_string(&mut names)
                    .ok()?;
                return summary("Access - tables", names.lines().map(str::to_owned));
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

pub(super) fn camera_preview(path: &Path) -> Option<image::DynamicImage> {
    use std::io::SeekFrom;
    let mut file = std::io::BufReader::new(File::open(path).ok()?);
    let length = file.get_ref().metadata().ok()?.len();
    let mut header = [0; 8];
    file.read_exact(&mut header).ok()?;
    let little = match &header[..4] {
        b"II\x2a\x00" => true,
        b"MM\x00\x2a" => false,
        _ => return None,
    };
    let u16_at = |bytes: &[u8]| {
        let value = [bytes[0], bytes[1]];
        if little {
            u16::from_le_bytes(value)
        } else {
            u16::from_be_bytes(value)
        }
    };
    let u32_at = |bytes: &[u8]| {
        let value = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if little {
            u32::from_le_bytes(value)
        } else {
            u32::from_be_bytes(value)
        }
    };
    let mut pending = vec![u32_at(&header[4..])];
    let mut visited = std::collections::HashSet::new();
    for _ in 0..12 {
        let next = pending.pop()?;
        if next == 0 || u64::from(next) >= length || !visited.insert(next) {
            continue;
        }
        file.seek(SeekFrom::Start(next.into())).ok()?;
        let mut count = [0; 2];
        file.read_exact(&mut count).ok()?;
        let count = u16_at(&count);
        if count > 4096 {
            return None;
        }
        let mut offset = None;
        let mut size = None;
        let mut strip_offset = None;
        let mut strip_size = None;
        let mut compression = None;
        let mut subdirectories = None;
        for _ in 0..count {
            let mut entry = [0; 12];
            file.read_exact(&mut entry).ok()?;
            let tag = u16_at(&entry);
            let field_count = u32_at(&entry[4..]);
            if tag == 330
                && (2..=12).contains(&field_count)
                && matches!(u16_at(&entry[2..]), 4 | 13)
            {
                subdirectories = Some((u32_at(&entry[8..]), field_count));
                continue;
            }
            if field_count != 1 {
                continue;
            }
            let value = match u16_at(&entry[2..]) {
                3 => u16_at(&entry[8..]).into(),
                4 | 13 => u32_at(&entry[8..]),
                _ => continue,
            };
            match tag {
                259 => compression = Some(value),
                273 => strip_offset = Some(value),
                279 => strip_size = Some(value),
                330 => pending.push(value),
                513 => offset = Some(value),
                514 => size = Some(value),
                _ => {}
            }
        }
        let mut following = [0; 4];
        file.read_exact(&mut following).ok()?;
        let following = u32_at(&following);
        if following != 0 {
            pending.push(following);
        }
        if let Some((offset, count)) = subdirectories
            && u64::from(offset) + u64::from(count) * 4 <= length
        {
            file.seek(SeekFrom::Start(offset.into())).ok()?;
            for _ in 0..count {
                let mut offset = [0; 4];
                file.read_exact(&mut offset).ok()?;
                pending.push(u32_at(&offset));
            }
        }
        let strip = (compression == Some(7))
            .then(|| strip_offset.zip(strip_size))
            .flatten();
        for (offset, size) in offset.zip(size).into_iter().chain(strip) {
            if !(1..=16 << 20).contains(&size) || u64::from(offset) + u64::from(size) > length {
                continue;
            }
            file.seek(SeekFrom::Start(offset.into())).ok()?;
            let mut bytes = vec![0; size as usize];
            file.read_exact(&mut bytes).ok()?;
            if let Some(image) =
                super::preview::decode_embedded(&bytes, Some(image::ImageFormat::Jpeg))
            {
                return Some(image);
            }
        }
    }
    None
}

pub(super) fn summary(title: &str, lines: impl IntoIterator<Item = String>) -> Option<String> {
    let mut lines = lines
        .into_iter()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty());
    let first = lines.next()?;
    let mut result = title.chars().take(32).collect::<String>();
    for line in std::iter::once(first).chain(lines).take(6) {
        result.push('\n');
        result.extend(line.chars().filter(|c| !c.is_control()).take(32));
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn package(parts: &[(&str, &str)]) -> zip::ZipArchive<Cursor<Vec<u8>>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for &(name, xml) in parts {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
        }
        zip::ZipArchive::new(zip.finish().unwrap()).unwrap()
    }

    #[test]
    fn office_excerpt_uses_text_cells_and_document_order() {
        let mut word = package(&[(
            "word/document.xml",
            r#"<w:document xmlns:w="urn:word"><w:body><w:p><w:r><w:t>First </w:t></w:r><w:r><w:t>note &amp; plan</w:t></w:r></w:p></w:body></w:document>"#,
        )]);
        assert_eq!(
            package_excerpt(&mut word, "docm").as_deref(),
            Some("Word\nFirst note & plan")
        );

        let mut excel = package(&[
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="urn:relationship"><sheets><sheet name="Hidden" state="hidden" r:id="r1"/><sheet name="Sales" r:id="r2"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="r2" Target="/xl/worksheets/sheet4.xml"/></Relationships>"#,
            ),
            (
                "xl/worksheets/sheet4.xml",
                r#"<worksheet><sheetData><row><c t="s"><v>0</v></c><c><f>2*3</f><v>6</v></c><c t="b"><v>1</v></c></row></sheetData></worksheet>"#,
            ),
            (
                "xl/sharedStrings.xml",
                r#"<sst><si><r><t>Net</t></r><r><t> sales</t></r></si></sst>"#,
            ),
        ]);
        assert_eq!(
            package_excerpt(&mut excel, "xlsx").as_deref(),
            Some("Excel - Sales\nNet sal | 6 | TRUE")
        );

        let mut slides = package(&[
            (
                "ppt/presentation.xml",
                r#"<p:presentation xmlns:p="urn:ppt" xmlns:r="urn:relationship"><p:sldIdLst><p:sldId id="300" r:id="third" /></p:sldIdLst></p:presentation>"#,
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                r#"<Relationships><Relationship Id="third" Target="slides/slide3.xml"/></Relationships>"#,
            ),
            (
                "ppt/slides/slide3.xml",
                r#"<p:sld xmlns:p="urn:ppt" xmlns:a="urn:drawing"><a:p><a:r><a:t>Welcome</a:t></a:r></a:p></p:sld>"#,
            ),
            (
                "ppt/slides/slide1.xml",
                r#"<p:sld xmlns:p="urn:ppt" xmlns:a="urn:drawing"><a:p><a:r><a:t>Second</a:t></a:r></a:p></p:sld>"#,
            ),
        ]);
        assert_eq!(
            package_excerpt(&mut slides, "ppsx").as_deref(),
            Some("PowerPoint - first slide\nWelcome")
        );
    }

    #[test]
    fn previews_lightroom_catalog_and_adobe_project_artifacts() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let catalog = dir.path().join("Photos.lrcat");
        windows_sqlite::create_catalog_fixture(&catalog);
        assert_eq!(
            lightroom_catalog(&catalog).as_deref(),
            Some("Lightroom catalog - files\nPortrait.dng")
        );
        let project = dir.path().join("Short.prproj");
        let mut zip =
            flate2::write::GzEncoder::new(File::create(&project)?, flate2::Compression::fast());
        zip.write_all(b"<PremiereData><Name>Opening credits</Name></PremiereData>")?;
        zip.finish()?;
        assert_eq!(
            adobe_preview(&project, "prproj").unwrap().into_rgba8(),
            super::super::preview::page("Premiere Pro project\nOpening credits").into_rgba8()
        );
        let after_effects = dir.path().join("Motion.aepx");
        std::fs::write(
            &after_effects,
            b"<AfterEffects><string>Intro composition</string></AfterEffects>",
        )?;
        assert_eq!(
            adobe_preview(&after_effects, "aepx").unwrap().into_rgba8(),
            super::super::preview::page("After Effects project\nIntro composition").into_rgba8()
        );
        Ok(())
    }

    #[test]
    fn reads_an_embedded_camera_jpeg() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Photo.dng");
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(&[230, 20, 10], 1, 1, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut bytes = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
        bytes.extend(2u16.to_le_bytes());
        for (tag, value) in [(513u16, 38u32), (514, jpeg.len() as u32)] {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(4u16.to_le_bytes());
            bytes.extend(1u32.to_le_bytes());
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend([0; 4]);
        bytes.extend(jpeg);
        std::fs::write(&path, bytes)?;
        assert!(camera_preview(&path).unwrap().into_rgb8().get_pixel(0, 0)[0] > 210);
        Ok(())
    }

    #[test]
    #[ignore = "Requires the Microsoft Access Database Engine and ADOX"]
    fn reads_access_tables_when_the_driver_is_installed() -> std::io::Result<()> {
        use std::os::windows::process::CommandExt;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("preview.accdb");
        let powershell = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let script = r#"
            $ErrorActionPreference = 'Stop'
            $builder = [System.Data.OleDb.OleDbConnectionStringBuilder]::new()
            $builder.Provider = 'Microsoft.ACE.OLEDB.16.0'
            $builder['Data Source'] = $env:GRID_ACCESS_PREVIEW_PATH
            $catalog = New-Object -ComObject ADOX.Catalog
            $catalog.Create($builder.ConnectionString)
            $catalog.ActiveConnection.Execute('CREATE TABLE PreviewFixture (Item TEXT)')
            $catalog.ActiveConnection.Close()
        "#;
        let output = std::process::Command::new(powershell)
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("GRID_ACCESS_PREVIEW_PATH", &path)
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            access_excerpt(&path).as_deref(),
            Some("Access - tables\nPreviewFixture")
        );
        Ok(())
    }
}
