#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::DynamicImage;
use serde::{Deserialize, Serialize};
use slint::{Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

slint::include_modules!();

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const GITHUB_RELEASE_API: &str = "https://api.github.com/repos/Kingkong117z/StokNiaga/releases/latest";

const MAX_PHOTOS: usize = 3;
const MAX_IMG_DIM: u32 = 1024;
const JPEG_QUALITY: u8 = 82;

fn open_external_url(raw: &str) -> Result<String, String> {
    let u = raw.trim();
    if u.is_empty() {
        return Err("Link kosong.".into());
    }
    if u.starts_with("http://") || u.starts_with("https://") {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("cmd")
                .args(["/C", "start", "", u])
                .creation_flags(0x08000000)
                .spawn()
                .map_err(|e| format!("Gagal membuka link: {e}"))?;
        }
        Ok(format!("Membuka link: {u}"))
    } else {
        arboard::Clipboard::new()
            .and_then(|mut cb| cb.set_text(u))
            .map_err(|_| "Gagal menyalin nama toko/link.".to_string())?;
        Ok(format!("Teks toko disalin: {u}"))
    }
}

fn parse_ver(v: &str) -> (u32, u32, u32) {
    let clean = v.trim().trim_start_matches('v').trim_start_matches('V');
    let mut it = clean.split('.').map(|s| s.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

fn check_latest_release() -> Result<(String, String, String), String> {
    let resp = ureq::get(GITHUB_RELEASE_API)
        .set("User-Agent", "StokNiaga-Updater")
        .timeout(std::time::Duration::from_secs(10))
        .call()
        .map_err(|e| format!("Gagal cek update: {e}"))?;
    let body = resp.into_string().map_err(|e| format!("Gagal baca respon: {e}"))?;
    let json: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("Respon tidak valid: {e}"))?;
    let tag = json["tag_name"].as_str().unwrap_or("").to_string();
    let changelog_raw = json["body"].as_str().unwrap_or("").trim().to_string();
    let changelog = if changelog_raw.is_empty() {
        "Tidak ada catatan rilis tertulis untuk versi ini.".to_string()
    } else {
        changelog_raw
    };
    let dl_url = json["assets"]
        .as_array()
        .and_then(|arr| {
            arr.iter().find(|a| {
                a["name"].as_str().map(|n| n.to_lowercase().ends_with(".exe")).unwrap_or(false)
            })
        })
        .and_then(|a| a["browser_download_url"].as_str())
        .unwrap_or("")
        .to_string();
    if tag.is_empty() || dl_url.is_empty() {
        return Err("Belum ada rilis .exe di GitHub Releases.".into());
    }
    Ok((tag, dl_url, changelog))
}

fn download_and_restart_update(url: &str, ui_w: slint::Weak<AppWindow>) -> Result<(), String> {
    let exe_path = std::env::current_exe().map_err(|e| format!("Path exe gagal: {e}"))?;
    let dir = exe_path.parent().ok_or("Folder exe tidak ditemukan")?;
    let new_exe = dir.join("stokniaga.exe.new");
    let bat_path = dir.join("update.bat");

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(30))
        .build();

    let mut last_err = String::new();
    let mut ok_download = false;

    for attempt in 1..=3 {
        if attempt > 1 {
            let ui_r = ui_w.clone();
            let _ = ui_r.upgrade_in_event_loop(move |ui| {
                ui.set_update_progress(0.0);
                ui.set_update_progress_text(format!("Koneksi terputus, mencoba ulang ({attempt}/3)...").into());
            });
            std::thread::sleep(std::time::Duration::from_secs(2));
        }

        let resp = match agent.get(url).set("User-Agent", "StokNiaga-Updater").call() {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("Gagal download update: {e}");
                continue;
            }
        };

        let total: u64 = resp
            .header("Content-Length")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);

        let mut reader = resp.into_reader();
        let mut file = File::create(&new_exe).map_err(|e| format!("Gagal buat file sementara: {e}"))?;
        let mut buf = [0u8; 64 * 1024];
        let mut downloaded: u64 = 0;
        let mut last_pct: i32 = -1;
        let mut failed = false;

        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    std::io::Write::write_all(&mut file, &buf[..n])
                        .map_err(|e| format!("Gagal simpan update: {e}"))?;
                    downloaded += n as u64;

                    let (pct, text) = if total > 0 {
                        let p = ((downloaded as f64 / total as f64) * 100.0).min(100.0) as i32;
                        let mb_d = downloaded as f64 / (1024.0 * 1024.0);
                        let mb_t = total as f64 / (1024.0 * 1024.0);
                        (p, format!("Mengunduh... {p}% ({mb_d:.1} / {mb_t:.1} MB)"))
                    } else {
                        let mb_d = downloaded as f64 / (1024.0 * 1024.0);
                        (50, format!("Mengunduh... {mb_d:.1} MB"))
                    };

                    if pct != last_pct || downloaded == total {
                        last_pct = pct;
                        let ui_p = ui_w.clone();
                        let frac = if total > 0 { (downloaded as f32 / total as f32).clamp(0.0, 1.0) } else { 0.5 };
                        let _ = ui_p.upgrade_in_event_loop(move |ui| {
                            ui.set_update_progress(frac);
                            ui.set_update_progress_text(text.into());
                        });
                    }
                }
                Err(e) => {
                    last_err = format!("Gagal baca stream: {e}");
                    failed = true;
                    break;
                }
            }
        }
        drop(file);
        if !failed {
            ok_download = true;
            break;
        }
    }

    if !ok_download {
        return Err(last_err);
    }

    let ui_done = ui_w.clone();
    let _ = ui_done.upgrade_in_event_loop(|ui| {
        ui.set_update_progress(1.0);
        ui.set_update_progress_text("Selesai! Merestart aplikasi...".into());
    });

    let bat = format!(
        "@echo off\r\n\
         timeout /t 2 /nobreak >nul\r\n\
         move /y \"{}\" \"{}\" >nul\r\n\
         start \"\" \"{}\"\r\n\
         del \"%~f0\"\r\n",
        new_exe.display(),
        exe_path.display(),
        exe_path.display()
    );
    fs::write(&bat_path, bat).map_err(|e| format!("Gagal buat script update: {e}"))?;

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", &bat_path.to_string_lossy()])
            .creation_flags(0x08000000)
            .spawn()
            .map_err(|e| format!("Gagal jalankan updater: {e}"))?;
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Product {
    id: String,
    nama: String,
    kategori: String,
    stok: i32,
    harga_modal: i32,
    harga_jual: i32,
    #[serde(default)]
    deskripsi: String,
    #[serde(default)]
    link_beli: String,
    #[serde(default)]
    foto: String,
    #[serde(default)]
    fotos: Vec<String>,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
}

impl Product {
    fn all_fotos(&self) -> Vec<String> {
        if !self.fotos.is_empty() {
            self.fotos.iter().take(MAX_PHOTOS).cloned().collect()
        } else if !self.foto.is_empty() {
            vec![self.foto.clone()]
        } else {
            Vec::new()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SaleRecord {
    id: String,
    item_id: String,
    item_nama: String,
    kategori: String,
    qty: i32,
    omzet: i32,
    untung: i32,
    timestamp_epoch: i64,
    tanggal: String,
    date_key: String,
    #[serde(default)]
    is_digital: bool,
    #[serde(default)]
    note: String,
    #[serde(default)]
    is_bon: bool,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Store {
    products: Vec<Product>,
    total_untung_terjual: i64,
    #[serde(default)]
    sales: Vec<SaleRecord>,
}

enum PendingPhoto {
    Existing(String),
    File(PathBuf),
    Raw { bytes: Vec<u8> },
    Rgba { width: u32, height: u32, bytes: Vec<u8> },
}

fn is_digital_category(kat: &str) -> bool {
    let k = kat.trim().to_lowercase();
    ["pulsa", "token", "digital", "kuota", "voucher", "game", "topup", "e-wallet", "dana", "ovo", "gopay", "listrik", "lain"]
        .iter()
        .any(|w| k.contains(w))
}

fn matches_digital_subfilter(kat: &str, filter: &str) -> bool {
    let f = filter.trim().to_lowercase();
    if f.is_empty() || f == "semua" {
        return true;
    }
    let k = kat.trim().to_lowercase();
    match f.as_str() {
        "pulsa" => k.contains("pulsa") || k.contains("kuota"),
        "token" => k.contains("token") || k.contains("listrik"),
        "topup" => k.contains("topup") || k.contains("game") || k.contains("voucher"),
        "ewallet" => k.contains("e-wallet") || k.contains("dana") || k.contains("ovo") || k.contains("gopay"),
        "lainnya" => !k.contains("pulsa") && !k.contains("kuota") && !k.contains("token") && !k.contains("listrik")
            && !k.contains("topup") && !k.contains("game") && !k.contains("voucher")
            && !k.contains("e-wallet") && !k.contains("dana") && !k.contains("ovo") && !k.contains("gopay"),
        _ => true,
    }
}

fn wib_parts(epoch_secs: i64) -> (i64, u64, u64, i64, i64) {
    let secs = epoch_secs + 7 * 3600;
    let days = secs.div_euclid(86400);
    let day_secs = secs.rem_euclid(86400);
    let hour = day_secs / 3600;
    let minute = (day_secs % 3600) / 60;

    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d, hour, minute)
}

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn now_wib() -> String {
    let (y, m, d, h, min) = wib_parts(now_epoch());
    format!("{d:02}/{m:02}/{y:04} {h:02}:{min:02}")
}

fn date_key_of(epoch_secs: i64) -> String {
    let (y, m, d, _, _) = wib_parts(epoch_secs);
    format!("{y:04}-{m:02}-{d:02}")
}

fn fmt_rp(n: impl Into<i64>) -> String {
    let n: i64 = n.into();
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 { out.push('.'); }
        out.push(ch);
    }
    let formatted: String = out.chars().rev().collect();
    if neg { format!("-{formatted}") } else { formatted }
}

fn parse_rp(s: &str) -> i32 {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.parse::<i32>().unwrap_or(0)
}

fn unit_modal(input_modal: i32, stok: i32, is_total: bool) -> i32 {
    if is_total && stok > 0 { input_modal / stok } else { input_modal }
}

fn app_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn store_path() -> PathBuf {
    app_dir().join("data").join("stokniaga.json")
}

fn load_store(path: &Path) -> Store {
    let Ok(raw) = fs::read_to_string(path) else {
        return Store::default();
    };
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).unwrap_or_else(|_| {
        let _ = fs::copy(path, path.with_extension(format!("rusak-{}.json", now_epoch())));
        Store::default()
    })
}

fn save_store(path: &Path, store: &Store) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Gagal buat folder data: {e}"))?;
    }
    let json = serde_json::to_string_pretty(store).map_err(|e| format!("Gagal serialize: {e}"))?;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, json).and_then(|_| fs::rename(&tmp, path)).map_err(|e| format!("Gagal simpan file: {e}"))
}

fn write_compressed_jpeg(img: DynamicImage, dst: &Path) -> Result<(), String> {
    let resized = if img.width() > MAX_IMG_DIM || img.height() > MAX_IMG_DIM {
        img.resize(MAX_IMG_DIM, MAX_IMG_DIM, FilterType::Triangle)
    } else {
        img
    };
    let rgb = resized.into_rgb8();
    let file = File::create(dst).map_err(|e| format!("Gagal buat file foto: {e}"))?;
    let mut writer = BufWriter::new(file);
    let mut enc = JpegEncoder::new_with_quality(&mut writer, JPEG_QUALITY);
    enc.encode_image(&DynamicImage::ImageRgb8(rgb))
        .map_err(|e| format!("Gagal kompres foto: {e}"))
}

fn save_pending_photo(photo: PendingPhoto, id: &str, idx: usize) -> Result<String, String> {
    let dir = app_dir().join("images");
    fs::create_dir_all(&dir).map_err(|e| format!("Gagal buat folder images: {e}"))?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let rel = format!("images/{id}-{idx}-{stamp}.jpg");
    let dst = app_dir().join(&rel);
    match photo {
        PendingPhoto::Existing(old) => Ok(old),
        PendingPhoto::File(src) => {
            let img = image::open(&src).map_err(|e| format!("Gagal baca foto: {e}"))?;
            write_compressed_jpeg(img, &dst)?;
            Ok(rel)
        }
        PendingPhoto::Raw { bytes } => {
            let img = image::load_from_memory(&bytes).map_err(|e| format!("Format URL tidak didukung: {e}"))?;
            write_compressed_jpeg(img, &dst)?;
            Ok(rel)
        }
        PendingPhoto::Rgba { width, height, bytes } => {
            let rgba = image::RgbaImage::from_raw(width, height, bytes)
                .ok_or_else(|| "Data gambar clipboard tidak valid.".to_string())?;
            write_compressed_jpeg(DynamicImage::ImageRgba8(rgba), &dst)?;
            Ok(rel)
        }
    }
}

thread_local!(static THUMBS: RefCell<HashMap<String, Image>> = RefCell::default());

fn thumb(rel: &str) -> Image {
    THUMBS.with(|c| {
        if let Some(i) = c.borrow().get(rel) { return i.clone(); }
        let Ok(img) = image::open(app_dir().join(rel)) else { return Image::default() };
        let t = img.thumbnail(420, 420).into_rgba8();
        let out = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(t.as_raw(), t.width(), t.height()));
        let mut map = c.borrow_mut();
        if map.len() >= 20 {
            map.clear();
        }
        map.insert(rel.to_string(), out.clone());
        out
    })
}

fn empty_item_row() -> ItemRow {
    ItemRow {
        id: "".into(), nama: "".into(), kategori: "".into(), stok: 0,
        harga_jual_fmt: "0".into(), harga_modal_fmt: "0".into(),
        untung_fmt: "0".into(), untung_negatif: false,
        deskripsi: "".into(), link_beli: "".into(),
        created_at: "-".into(), updated_at: "-".into(),
        foto1: Image::default(), foto_count: 0, is_editing: false, is_digital: false,
    }
}

fn sale_matches_filter(s: &SaleRecord, period: &str, type_filter: &str, from: &str, to: &str, query: &str, now_sec: i64) -> bool {
    let q = query.trim().to_lowercase();
    if !q.is_empty()
        && !s.item_nama.to_lowercase().contains(&q)
        && !s.kategori.to_lowercase().contains(&q)
        && !s.note.to_lowercase().contains(&q)
    {
        return false;
    }
    let is_dig = s.is_digital || is_digital_category(&s.kategori);
    match type_filter {
        "fisik" => if is_dig { return false; },
        "digital" => if !is_dig { return false; },
        "bon" => if !s.is_bon { return false; },
        _ => {}
    }
    let f = from.trim();
    let t = to.trim();
    if !f.is_empty() && s.date_key.as_str() < f { return false; }
    if !t.is_empty() && s.date_key.as_str() > t { return false; }

    let (ny, nm, _, _, _) = wib_parts(now_sec);
    let today = date_key_of(now_sec);
    match period {
        "day" => s.date_key == today,
        "week" => s.timestamp_epoch >= now_sec - 7 * 86400,
        "month" => s.date_key.starts_with(&format!("{ny:04}-{nm:02}")),
        "year" => s.date_key.starts_with(&format!("{ny:04}-")),
        _ => true,
    }
}

fn format_wa_text(p: &Product) -> String {
    let digital = is_digital_category(&p.kategori);
    let mut lines = vec![
        format!("*{}*", p.nama),
        format!("Kategori: {}", p.kategori),
        format!("Harga: Rp {}", fmt_rp(p.harga_jual)),
        if digital && p.stok == 0 {
            "Stok: Tidak terbatas".to_string()
        } else if digital {
            "Status: Produk Digital Tersedia".to_string()
        } else {
            format!("Stok: {}", p.stok)
        },
    ];
    if !p.deskripsi.trim().is_empty() {
        lines.push(format!("\n{}", p.deskripsi.trim()));
    }
    lines.join("\n")
}

fn format_receipt_text(rec: &SaleRecord) -> String {
    let mut lines = vec![
        "===== NOTA STOKNIAGA =====".to_string(),
        format!("Tanggal : {}", rec.tanggal),
        format!("Produk  : {} ({})", rec.item_nama, rec.kategori),
        format!("Jumlah  : {}", rec.qty),
        format!("Total   : Rp {}", fmt_rp(rec.omzet)),
        format!("Status  : {}", if rec.is_bon { "BON (Belum Lunas)" } else { "LUNAS" }),
    ];
    if !rec.note.trim().is_empty() {
        lines.push(format!("Tujuan  : {}", rec.note.trim()));
    }
    lines.push("Terima kasih!".to_string());
    lines.join("\n")
}

fn refresh_ui(ui: &AppWindow, store: &Store, editing_id: Option<&str>) {
    let tab = ui.get_active_tab();
    let q = ui.get_query().trim().to_lowercase();
    let dig_sub = ui.get_dig_subfilter();
    let sort_mode = ui.get_sort_mode();

    let mut filtered_products: Vec<&Product> = store
        .products
        .iter()
        .filter(|p| {
            let digital = is_digital_category(&p.kategori);
            let tab_ok = if tab == 1 {
                digital && matches_digital_subfilter(&p.kategori, dig_sub.as_str())
            } else {
                !digital
            };
            tab_ok && (q.is_empty()
                || p.nama.to_lowercase().contains(&q)
                || p.kategori.to_lowercase().contains(&q)
                || p.deskripsi.to_lowercase().contains(&q)
                || p.link_beli.to_lowercase().contains(&q))
        })
        .collect();

    match sort_mode.as_str() {
        "stok" => filtered_products.sort_by_key(|p| p.stok),
        "nama" => filtered_products.sort_by(|a, b| a.nama.to_lowercase().cmp(&b.nama.to_lowercase())),
        "untung" => filtered_products.sort_by(|a, b| (b.harga_jual - b.harga_modal).cmp(&(a.harga_jual - a.harga_modal))),
        _ => {}
    }

    let items: Vec<ItemRow> = filtered_products
        .into_iter()
        .map(|p| {
            let fotos = p.all_fotos();
            let first_img = fotos.first().map(|rel| thumb(rel)).unwrap_or_default();
            let untung = p.harga_jual - p.harga_modal;
            ItemRow {
                id: p.id.clone().into(),
                nama: p.nama.clone().into(),
                kategori: p.kategori.clone().into(),
                stok: p.stok,
                harga_jual_fmt: fmt_rp(p.harga_jual).into(),
                harga_modal_fmt: fmt_rp(p.harga_modal).into(),
                untung_fmt: fmt_rp(untung).into(),
                untung_negatif: untung < 0,
                deskripsi: p.deskripsi.clone().into(),
                link_beli: p.link_beli.clone().into(),
                created_at: (if p.created_at.is_empty() { "-" } else { &p.created_at }).into(),
                updated_at: (if p.updated_at.is_empty() { "-" } else { &p.updated_at }).into(),
                foto1: first_img,
                foto_count: fotos.len() as i32,
                is_editing: editing_id == Some(p.id.as_str()),
                is_digital: is_digital_category(&p.kategori),
            }
        })
        .collect();

    let cols = if tab == 1 { 3 } else { 5 };
    let grid_rows: Vec<GridRow> = items
        .chunks(cols)
        .map(|chunk| GridRow {
            c0: chunk.first().cloned().unwrap_or_else(empty_item_row),
            c1: chunk.get(1).cloned().unwrap_or_else(empty_item_row),
            c2: chunk.get(2).cloned().unwrap_or_else(empty_item_row),
            c3: chunk.get(3).cloned().unwrap_or_else(empty_item_row),
            c4: chunk.get(4).cloned().unwrap_or_else(empty_item_row),
            count: chunk.len() as i32,
        })
        .collect();

    let now_sec = now_epoch();
    let period = ui.get_hist_period();
    let type_filter = ui.get_hist_type();
    let from = ui.get_hist_from();
    let to = ui.get_hist_to();
    let hq = ui.get_hist_query();

    let mut filtered_qty = 0i64;
    let mut filtered_omzet = 0i64;
    let mut filtered_untung = 0i64;
    let mut filtered_bon = 0i64;
    let sale_rows: Vec<SaleRow> = store
        .sales
        .iter()
        .rev()
        .filter(|s| sale_matches_filter(s, period.as_str(), type_filter.as_str(), from.as_str(), to.as_str(), hq.as_str(), now_sec))
        .map(|s| {
            filtered_qty += i64::from(s.qty);
            filtered_omzet += i64::from(s.omzet);
            filtered_untung += i64::from(s.untung);
            if s.is_bon {
                filtered_bon += i64::from(s.omzet);
            }
            let is_dig = s.is_digital || is_digital_category(&s.kategori);
            SaleRow {
                id: s.id.clone().into(),
                item_nama: s.item_nama.clone().into(),
                kategori: s.kategori.clone().into(),
                qty: s.qty,
                omzet_fmt: fmt_rp(s.omzet).into(),
                untung_fmt: fmt_rp(s.untung).into(),
                tanggal: s.tanggal.clone().into(),
                note: s.note.clone().into(),
                is_bon: s.is_bon,
                is_digital: is_dig,
            }
        })
        .collect();

    let total_stok: i32 = store.products.iter().filter(|p| !is_digital_category(&p.kategori)).map(|p| p.stok).sum();
    let total_bon_all: i64 = store.sales.iter().filter(|s| s.is_bon).map(|s| i64::from(s.omzet)).sum();

    ui.set_grid_rows(ModelRc::from(Rc::new(VecModel::from(grid_rows))));
    ui.set_sale_rows(ModelRc::from(Rc::new(VecModel::from(sale_rows.clone()))));
    ui.set_hist_summary(
        format!(
            "{} transaksi  •  Qty: {}  •  Omzet: Rp {}  •  Untung: Rp {}  •  Bon: Rp {}",
            sale_rows.len(),
            fmt_rp(filtered_qty),
            fmt_rp(filtered_omzet),
            fmt_rp(filtered_untung),
            fmt_rp(filtered_bon)
        )
        .into(),
    );
    let low = store.products.iter().filter(|p| !is_digital_category(&p.kategori) && p.stok <= 3).count();
    ui.set_stok_menipis(low as i32);
    ui.set_total_item(fmt_rp(store.products.len() as i32).into());
    ui.set_total_stok(fmt_rp(total_stok).into());
    ui.set_total_untung_fmt(fmt_rp(store.total_untung_terjual).into());
    ui.set_total_bon_fmt(fmt_rp(total_bon_all).into());
}

fn sell_qty_item(
    store: &mut Store,
    id: &str,
    qty: i32,
    override_modal: i32,
    override_jual: i32,
    note: String,
    is_bon: bool,
) -> Result<SaleRecord, String> {
    if qty <= 0 { return Err("Jumlah terjual minimal 1.".into()); }
    let Some(p) = store.products.iter_mut().find(|p| p.id == id) else {
        return Err("Item tidak ditemukan.".into());
    };
    let is_dig = is_digital_category(&p.kategori);
    let unlimited = is_dig && p.stok == 0;
    if !unlimited {
        if p.stok <= 0 { return Err("Stok habis.".into()); }
        if qty > p.stok { return Err(format!("Stok tidak cukup (tersisa {}).", p.stok)); }
        p.stok -= qty;
    }
    let modal_use = if override_modal > 0 { override_modal } else { p.harga_modal };
    let jual_use = if override_jual > 0 { override_jual } else { p.harga_jual };
    let now_sec = now_epoch();
    let now_str = now_wib();
    let omzet = jual_use.saturating_mul(qty);
    let untung = (jual_use - modal_use).saturating_mul(qty);
    p.updated_at = now_str.clone();
    let rec = SaleRecord {
        id: format!("sale-{}-{}", now_sec, store.sales.len() + 1),
        item_id: p.id.clone(),
        item_nama: p.nama.clone(),
        kategori: p.kategori.clone(),
        qty,
        omzet,
        untung,
        timestamp_epoch: now_sec,
        tanggal: now_str,
        date_key: date_key_of(now_sec),
        is_digital: is_dig,
        note: note.trim().to_string(),
        is_bon,
    };
    store.sales.push(rec.clone());
    store.total_untung_terjual += i64::from(untung);
    Ok(rec)
}

fn reset_form(ui: &AppWindow, editing_id: &Rc<RefCell<Option<String>>>, pending: &Rc<RefCell<Vec<PendingPhoto>>>) {
    *editing_id.borrow_mut() = None;
    pending.borrow_mut().clear();
    ui.set_is_editing(false);
    ui.set_editing_label("".into());
    ui.set_f_nama("".into());
    let is_dig = ui.get_active_tab() == 1;
    ui.set_f_kategori(if is_dig { "Pulsa".into() } else { "Barang".into() });
    ui.set_f_stok(if is_dig { "0".into() } else { "1".into() });
    ui.set_f_modal("0".into());
    ui.set_f_modal_is_total(false);
    ui.set_f_jual("0".into());
    ui.set_f_deskripsi("".into());
    ui.set_f_link_beli("".into());
    ui.set_f_foto_url("".into());
    ui.set_f_foto_label(format!("0/{MAX_PHOTOS} foto").into());
}

fn update_preview(ui: &AppWindow, title: &str, paths: &[String], idx: usize) {
    if paths.is_empty() {
        ui.set_preview_open(false);
        return;
    }
    let safe_idx = idx % paths.len();
    if let Ok(img) = Image::load_from_path(&app_dir().join(&paths[safe_idx])) {
        ui.set_preview_title(title.into());
        ui.set_preview_image(img);
        ui.set_preview_index(safe_idx as i32);
        ui.set_preview_total(paths.len() as i32);
        ui.set_preview_open(true);
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let path = store_path();
    let store = Rc::new(RefCell::new(load_store(&path)));
    let pending: Rc<RefCell<Vec<PendingPhoto>>> = Rc::new(RefCell::new(Vec::new()));
    let editing_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let selling_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let restock_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let delete_sale_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let preview_state: Rc<RefCell<(String, Vec<String>, usize)>> =
        Rc::new(RefCell::new((String::new(), Vec::new(), 0)));

    ui.set_app_version(format!("v{APP_VERSION}").into());
    ui.set_update_btn_text("Cek update".into());
    ui.set_update_available(false);

    // Auto-cek update di background (senyap)
    {
        let ui_w = ui.as_weak();
        std::thread::spawn(move || {
            if let Ok((tag, url, changelog)) = check_latest_release() {
                if parse_ver(&tag) > parse_ver(APP_VERSION) {
                    let tag_c = tag.clone();
                    let _ = ui_w.upgrade_in_event_loop(move |ui| {
                        ui.set_update_available(true);
                        ui.set_update_tag(tag_c.clone().into());
                        ui.set_update_dl_url(url.into());
                        ui.set_update_changelog(changelog.into());
                        ui.set_update_btn_text(format!("🔔 Update {tag_c}").into());
                    });
                }
            }
        });
    }

    // Tombol Cek / Install Update
    {
        let ui_w = ui.as_weak();
        ui.on_check_or_install_update(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            if ui.get_update_downloading() { return; }
            if ui.get_update_available() && !ui.get_update_dl_url().is_empty() {
                let tag = ui.get_update_tag().to_string();
                let msg = format!("updater baru tersedia {tag} dan konfirm untuk update");
                ui.set_update_dialog_msg(msg.clone().into());
                ui.set_update_dialog_can_install(true);
                ui.set_update_progress(0.0);
                ui.set_update_progress_text("".into());
                ui.set_update_dialog_open(true);
                ui.set_status(msg.into());
                return;
            }
            ui.set_status("Mengecek update di GitHub...".into());
            ui.set_update_btn_text("Mengecek...".into());
            let ui_bg = ui_w.clone();
            std::thread::spawn(move || {
                let res = check_latest_release();
                let _ = ui_bg.upgrade_in_event_loop(move |ui| {
                    match res {
                        Ok((tag, dl_url, changelog)) => {
                            if parse_ver(&tag) > parse_ver(APP_VERSION) {
                                let msg = format!("updater baru tersedia {tag} dan konfirm untuk update");
                                ui.set_update_available(true);
                                ui.set_update_tag(tag.clone().into());
                                ui.set_update_dl_url(dl_url.into());
                                ui.set_update_changelog(changelog.into());
                                ui.set_update_btn_text(format!("🔔 Update {tag}").into());
                                ui.set_update_dialog_msg(msg.clone().into());
                                ui.set_update_dialog_can_install(true);
                                ui.set_update_progress(0.0);
                                ui.set_update_progress_text("".into());
                                ui.set_update_dialog_open(true);
                                ui.set_status(msg.into());
                            } else {
                                ui.set_update_available(false);
                                ui.set_update_changelog("".into());
                                ui.set_update_btn_text("Cek update".into());
                                ui.set_update_dialog_msg("sudah versi paling baru".into());
                                ui.set_update_dialog_can_install(false);
                                ui.set_update_dialog_open(true);
                                ui.set_status("sudah versi paling baru".into());
                            }
                        }
                        Err(e) => {
                            ui.set_update_btn_text("Cek update".into());
                            ui.set_update_changelog("".into());
                            ui.set_update_dialog_msg(e.clone().into());
                            ui.set_update_dialog_can_install(false);
                            ui.set_update_dialog_open(true);
                            ui.set_status(e.into());
                        }
                    }
                });
            });
        });
    }

    // Tutup / Konfirmasi popup update
    {
        let ui_w = ui.as_weak();
        ui.on_close_update_dialog(move || {
            if let Some(ui) = ui_w.upgrade() {
                if !ui.get_update_downloading() {
                    ui.set_update_dialog_open(false);
                }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_confirm_update_install(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            if ui.get_update_downloading() { return; }
            let url = ui.get_update_dl_url().to_string();
            if url.is_empty() { ui.set_update_dialog_open(false); return; }
            ui.set_update_downloading(true);
            ui.set_update_dialog_can_install(false);
            ui.set_update_progress(0.0);
            ui.set_update_progress_text("Menghubungkan ke server...".into());
            ui.set_status("Mengunduh update...".into());
            let ui_bg = ui_w.clone();
            std::thread::spawn(move || {
                match download_and_restart_update(&url, ui_bg.clone()) {
                    Ok(()) => std::process::exit(0),
                    Err(e) => {
                        let _ = ui_bg.upgrade_in_event_loop(move |ui| {
                            ui.set_update_downloading(false);
                            ui.set_update_dialog_msg(e.clone().into());
                            ui.set_update_dialog_can_install(false);
                            ui.set_update_progress_text("".into());
                            ui.set_status(e.into());
                        });
                    }
                }
            });
        });
    }

    // Buka link eksternal
    {
        let ui_w = ui.as_weak();
        ui.on_open_link(move |url| {
            let Some(ui) = ui_w.upgrade() else { return; };
            match open_external_url(url.as_str()) {
                Ok(msg) => ui.set_status(msg.into()),
                Err(e) => ui.set_status(e.into()),
            }
        });
    }

    refresh_ui(&ui, &store.borrow(), None);
    ui.set_status(format!("Data: {}", path.display()).into());

    // Switch Tab
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let editing_id = editing_id.clone();
        ui.on_switch_tab(move |t| {
            if let Some(ui) = ui_w.upgrade() {
                ui.set_active_tab(t);
                if !ui.get_is_editing() && t != 2 {
                    ui.set_f_kategori(if t == 1 { "Pulsa".into() } else { "Barang".into() });
                    ui.set_f_stok(if t == 1 { "0".into() } else { "1".into() });
                }
                refresh_ui(&ui, &store.borrow(), editing_id.borrow().as_deref());
            }
        });
    }

    // Sub-filter Produk Digital & Sortir Katalog
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let editing_id = editing_id.clone();
        ui.on_set_dig_subfilter(move |f| {
            if let Some(ui) = ui_w.upgrade() {
                ui.set_dig_subfilter(f);
                refresh_ui(&ui, &store.borrow(), editing_id.borrow().as_deref());
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let editing_id = editing_id.clone();
        ui.on_set_sort_mode(move |m| {
            if let Some(ui) = ui_w.upgrade() {
                ui.set_sort_mode(m);
                refresh_ui(&ui, &store.borrow(), editing_id.borrow().as_deref());
            }
        });
    }

    // Format ribuan
    {
        let ui_w = ui.as_weak();
        ui.on_format_modal(move |t| {
            if let Some(ui) = ui_w.upgrade() {
                let s = fmt_rp(parse_rp(t.as_str()));
                if t.as_str() != s { ui.set_f_modal(s.into()); }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_format_jual(move |t| {
            if let Some(ui) = ui_w.upgrade() {
                let s = fmt_rp(parse_rp(t.as_str()));
                if t.as_str() != s { ui.set_f_jual(s.into()); }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_format_sell_modal(move |t| {
            if let Some(ui) = ui_w.upgrade() {
                let s = fmt_rp(parse_rp(t.as_str()));
                if t.as_str() != s { ui.set_sell_modal(s.into()); }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_format_sell_jual(move |t| {
            if let Some(ui) = ui_w.upgrade() {
                let s = fmt_rp(parse_rp(t.as_str()));
                if t.as_str() != s { ui.set_sell_jual(s.into()); }
            }
        });
    }

    // Cari katalog
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let editing_id = editing_id.clone();
        ui.on_search_changed(move |_| {
            if let Some(ui) = ui_w.upgrade() {
                refresh_ui(&ui, &store.borrow(), editing_id.borrow().as_deref());
            }
        });
    }

    // Filter riwayat
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let editing_id = editing_id.clone();
        ui.on_set_hist_period(move |p| {
            if let Some(ui) = ui_w.upgrade() {
                ui.set_hist_period(p);
                refresh_ui(&ui, &store.borrow(), editing_id.borrow().as_deref());
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let editing_id = editing_id.clone();
        ui.on_set_hist_type(move |t| {
            if let Some(ui) = ui_w.upgrade() {
                ui.set_hist_type(t);
                refresh_ui(&ui, &store.borrow(), editing_id.borrow().as_deref());
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let editing_id = editing_id.clone();
        ui.on_hist_filter_changed(move || {
            if let Some(ui) = ui_w.upgrade() {
                refresh_ui(&ui, &store.borrow(), editing_id.borrow().as_deref());
            }
        });
    }

    // Tandai Bon jadi Lunas
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let editing_id = editing_id.clone();
        ui.on_mark_sale_lunas(move |sid| {
            if let Some(ui) = ui_w.upgrade() {
                let mut st = store.borrow_mut();
                if let Some(rec) = st.sales.iter_mut().find(|s| s.id == sid.as_str()) {
                    rec.is_bon = false;
                    let nama = rec.item_nama.clone();
                    let _ = save_store(&path, &st);
                    refresh_ui(&ui, &st, editing_id.borrow().as_deref());
                    ui.set_status(format!("Transaksi '{nama}' ditandai LUNAS.").into());
                }
            }
        });
    }

    // Salin Nota WA dari Riwayat
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        ui.on_copy_sale_receipt(move |sid| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let st = store.borrow();
            if let Some(rec) = st.sales.iter().find(|s| s.id == sid.as_str()) {
                let txt = format_receipt_text(rec);
                match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(txt)) {
                    Ok(()) => ui.set_status(format!("Nota '{}' disalin ke clipboard!", rec.item_nama).into()),
                    Err(_) => ui.set_status("Gagal menyalin nota.".into()),
                }
            }
        });
    }

    // Popup Hapus Riwayat (bisa pilih kembalikan stok untuk barang fisik)
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let delete_sale_id = delete_sale_id.clone();
        ui.on_open_delete_sale(move |sid| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let st = store.borrow();
            if let Some(rec) = st.sales.iter().find(|s| s.id == sid.as_str()) {
                *delete_sale_id.borrow_mut() = Some(rec.id.clone());
                let is_dig = rec.is_digital || is_digital_category(&rec.kategori);
                ui.set_del_sale_label(format!("{} × {} (Rp {})", rec.item_nama, rec.qty, fmt_rp(rec.omzet)).into());
                ui.set_del_sale_can_restore(!is_dig);
                ui.set_del_sale_open(true);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let delete_sale_id = delete_sale_id.clone();
        ui.on_close_delete_sale(move || {
            *delete_sale_id.borrow_mut() = None;
            if let Some(ui) = ui_w.upgrade() { ui.set_del_sale_open(false); }
        });
    }
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let delete_sale_id = delete_sale_id.clone();
        let editing_id = editing_id.clone();
        ui.on_confirm_delete_sale(move |restore_stok| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let Some(sid) = delete_sale_id.borrow_mut().take() else { return; };
            let mut st = store.borrow_mut();
            let mut restored_qty = 0i32;
            let mut target_item_id = String::new();
            if let Some(pos) = st.sales.iter().position(|s| s.id == sid) {
                let rec = st.sales.remove(pos);
                if restore_stok {
                    target_item_id = rec.item_id;
                    restored_qty = rec.qty;
                }
            }
            if restore_stok && restored_qty > 0 {
                if let Some(p) = st.products.iter_mut().find(|p| p.id == target_item_id) {
                    p.stok += restored_qty;
                    p.updated_at = now_wib();
                }
            }
            st.total_untung_terjual = st.sales.iter().map(|s| i64::from(s.untung)).sum();
            let _ = save_store(&path, &st);
            ui.set_del_sale_open(false);
            refresh_ui(&ui, &st, editing_id.borrow().as_deref());
            ui.set_status(if restore_stok {
                format!("Riwayat dihapus & {restored_qty} stok dikembalikan.").into()
            } else {
                "1 riwayat penjualan dihapus.".into()
            });
        });
    }

    // Hapus riwayat terfilter (langsung dengan konfirmasi inline)
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let editing_id = editing_id.clone();
        ui.on_delete_filtered_sales(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let now_sec = now_epoch();
            let p = ui.get_hist_period();
            let tf = ui.get_hist_type();
            let f = ui.get_hist_from();
            let t = ui.get_hist_to();
            let q = ui.get_hist_query();
            let mut st = store.borrow_mut();
            let before = st.sales.len();
            st.sales.retain(|s| !sale_matches_filter(s, p.as_str(), tf.as_str(), f.as_str(), t.as_str(), q.as_str(), now_sec));
            let removed = before - st.sales.len();
            if removed == 0 {
                ui.set_status("Tidak ada riwayat yang cocok untuk dihapus.".into());
                return;
            }
            st.total_untung_terjual = st.sales.iter().map(|s| i64::from(s.untung)).sum();
            let _ = save_store(&path, &st);
            refresh_ui(&ui, &st, editing_id.borrow().as_deref());
            ui.set_status(format!("{removed} riwayat terfilter dihapus.").into());
        });
    }

    // Copy WA
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        ui.on_copy_wa(move |id| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let st = store.borrow();
            if let Some(p) = st.products.iter().find(|p| p.id == id.as_str()) {
                let txt = format_wa_text(p);
                match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(txt)) {
                    Ok(()) => ui.set_status(format!("Teks WA '{}' disalin!", p.nama).into()),
                    Err(_) => ui.set_status("Gagal menyalin ke clipboard.".into()),
                }
            }
        });
    }

    // Popup Restok Cepat (+Stok) Barang Fisik
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let restock_id = restock_id.clone();
        ui.on_open_restock(move |id| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let st = store.borrow();
            if let Some(p) = st.products.iter().find(|p| p.id == id.as_str()) {
                *restock_id.borrow_mut() = Some(p.id.clone());
                ui.set_restock_title(p.nama.clone().into());
                ui.set_restock_cur_stok(p.stok);
                ui.set_restock_qty("5".into());
                ui.set_restock_open(true);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let restock_id = restock_id.clone();
        ui.on_close_restock(move || {
            *restock_id.borrow_mut() = None;
            if let Some(ui) = ui_w.upgrade() { ui.set_restock_open(false); }
        });
    }
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let restock_id = restock_id.clone();
        let editing_id = editing_id.clone();
        ui.on_confirm_restock(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let Some(id) = restock_id.borrow_mut().take() else { return; };
            let add = parse_rp(ui.get_restock_qty().as_str());
            if add <= 0 {
                ui.set_status("Jumlah tambah stok minimal 1.".into());
                return;
            }
            let mut st = store.borrow_mut();
            if let Some(p) = st.products.iter_mut().find(|p| p.id == id) {
                p.stok += add;
                p.updated_at = now_wib();
                let nama = p.nama.clone();
                let new_stok = p.stok;
                let _ = save_store(&path, &st);
                ui.set_restock_open(false);
                refresh_ui(&ui, &st, editing_id.borrow().as_deref());
                ui.set_status(format!("Stok '{nama}' ditambah +{add} (sekarang {new_stok}).").into());
            }
        });
    }

    // Backup / Restore
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        ui.on_backup_data(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let name = format!("StokNiaga-Backup-{}.json", date_key_of(now_epoch()));
            if let Some(file) = rfd::FileDialog::new()
                .set_file_name(&name)
                .add_filter("JSON Backup", &["json"])
                .save_file()
            {
                match save_store(&file, &store.borrow()) {
                    Ok(()) => ui.set_status(format!("Backup disimpan: {}", file.display()).into()),
                    Err(e) => ui.set_status(e.into()),
                }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let editing_id = editing_id.clone();
        let pending = pending.clone();
        ui.on_restore_data(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            if let Some(file) = rfd::FileDialog::new()
                .add_filter("JSON Backup", &["json"])
                .pick_file()
            {
                match fs::read_to_string(&file).and_then(|raw| {
                    serde_json::from_str::<Store>(&raw)
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
                }) {
                    Ok(restored) => {
                        let _ = save_store(&path, &restored);
                        *store.borrow_mut() = restored;
                        reset_form(&ui, &editing_id, &pending);
                        refresh_ui(&ui, &store.borrow(), None);
                        ui.set_status("Restore data berhasil!".into());
                    }
                    Err(e) => ui.set_status(format!("Backup tidak valid: {e}").into()),
                }
            }
        });
    }

    // Upload / Paste / URL / Reset foto
    {
        let ui_w = ui.as_weak();
        let pending = pending.clone();
        ui.on_pick_photo(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let mut list = pending.borrow_mut();
            if list.len() >= MAX_PHOTOS { ui.set_status("Maksimal 3 foto per item.".into()); return; }
            if let Some(files) = rfd::FileDialog::new()
                .add_filter("Gambar", &["png", "jpg", "jpeg", "webp"])
                .pick_files()
            {
                for file in files {
                    if list.len() >= MAX_PHOTOS { break; }
                    list.push(PendingPhoto::File(file));
                }
                ui.set_f_foto_label(format!("{}/{MAX_PHOTOS} foto", list.len()).into());
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pending = pending.clone();
        ui.on_paste_photo(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let mut list = pending.borrow_mut();
            if list.len() >= MAX_PHOTOS { ui.set_status("Maksimal 3 foto per item.".into()); return; }
            match arboard::Clipboard::new().and_then(|mut cb| cb.get_image()) {
                Ok(img) => {
                    list.push(PendingPhoto::Rgba {
                        width: img.width as u32,
                        height: img.height as u32,
                        bytes: img.bytes.into_owned(),
                    });
                    ui.set_f_foto_label(format!("{}/{MAX_PHOTOS} foto", list.len()).into());
                    ui.set_status("Gambar di-paste (akan dikompres saat simpan).".into());
                }
                Err(_) => ui.set_status("Tidak ada gambar di clipboard.".into()),
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pending = pending.clone();
        ui.on_fetch_photo_url(move |url| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let mut list = pending.borrow_mut();
            if list.len() >= MAX_PHOTOS { ui.set_status("Maksimal 3 foto per item.".into()); return; }
            let u = url.trim();
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                ui.set_status("URL harus diawali http:// atau https://".into());
                return;
            }
            match ureq::get(u).timeout(std::time::Duration::from_secs(10)).call() {
                Ok(resp) => {
                    let mut bytes = Vec::new();
                    if resp.into_reader().take(12 * 1024 * 1024).read_to_end(&mut bytes).is_ok() && !bytes.is_empty() {
                        list.push(PendingPhoto::Raw { bytes });
                        ui.set_f_foto_url("".into());
                        ui.set_f_foto_label(format!("{}/{MAX_PHOTOS} foto", list.len()).into());
                        ui.set_status("Gambar URL diambil (akan dikompres saat simpan).".into());
                    } else {
                        ui.set_status("Gagal membaca data gambar URL.".into());
                    }
                }
                Err(e) => ui.set_status(format!("Gagal unduh URL: {e}").into()),
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pending = pending.clone();
        ui.on_clear_photos(move || {
            pending.borrow_mut().clear();
            if let Some(ui) = ui_w.upgrade() {
                ui.set_f_foto_label(format!("0/{MAX_PHOTOS} foto").into());
            }
        });
    }

    // Muat ulang
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let editing_id = editing_id.clone();
        ui.on_reload_data(move || {
            if let Some(ui) = ui_w.upgrade() {
                *store.borrow_mut() = load_store(&path);
                refresh_ui(&ui, &store.borrow(), editing_id.borrow().as_deref());
                ui.set_status("Data dimuat ulang.".into());
            }
        });
    }

    // Edit, Batal Edit, & Hapus Item
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let editing_id = editing_id.clone();
        let pending = pending.clone();
        ui.on_start_edit(move |id| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let st = store.borrow();
            if let Some(p) = st.products.iter().find(|p| p.id == id.as_str()) {
                *editing_id.borrow_mut() = Some(p.id.clone());
                let mut plist = pending.borrow_mut();
                plist.clear();
                for rel in p.all_fotos() { plist.push(PendingPhoto::Existing(rel)); }
                ui.set_is_editing(true);
                ui.set_editing_label(p.nama.clone().into());
                ui.set_f_nama(p.nama.clone().into());
                ui.set_f_kategori(p.kategori.clone().into());
                ui.set_f_stok(p.stok.to_string().into());
                ui.set_f_modal(fmt_rp(p.harga_modal).into());
                ui.set_f_modal_is_total(false);
                ui.set_f_jual(fmt_rp(p.harga_jual).into());
                ui.set_f_deskripsi(p.deskripsi.clone().into());
                ui.set_f_link_beli(p.link_beli.clone().into());
                ui.set_f_foto_url("".into());
                ui.set_f_foto_label(format!("{}/{MAX_PHOTOS} foto", plist.len()).into());
                ui.set_status(format!("Sedang mengedit: {}", p.nama).into());
                refresh_ui(&ui, &st, Some(p.id.as_str()));
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let editing_id = editing_id.clone();
        let pending = pending.clone();
        ui.on_cancel_edit(move || {
            if let Some(ui) = ui_w.upgrade() {
                reset_form(&ui, &editing_id, &pending);
                refresh_ui(&ui, &store.borrow(), None);
                ui.set_status("Edit dibatalkan.".into());
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let editing_id = editing_id.clone();
        let pending = pending.clone();
        ui.on_delete_editing_item(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let Some(eid) = editing_id.borrow().clone() else { return; };
            let mut st = store.borrow_mut();
            let nama = st.products.iter().find(|p| p.id == eid).map(|p| p.nama.clone()).unwrap_or_default();
            st.products.retain(|p| p.id != eid);
            let _ = save_store(&path, &st);
            reset_form(&ui, &editing_id, &pending);
            refresh_ui(&ui, &st, None);
            ui.set_status(format!("Item '{nama}' dihapus.").into());
        });
    }

    // Simpan Item
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let pending = pending.clone();
        let editing_id = editing_id.clone();
        ui.on_save_item(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let nama = ui.get_f_nama().trim().to_string();
            if nama.is_empty() { ui.set_status("Nama item tidak boleh kosong.".into()); return; }
            let kategori = {
                let k = ui.get_f_kategori().trim().to_string();
                if k.is_empty() { "Barang".to_string() } else { k }
            };
            let stok = ui.get_f_stok().trim().parse::<i32>().unwrap_or(0).max(0);
            let modal_raw = parse_rp(ui.get_f_modal().as_str());
            let harga_modal = unit_modal(modal_raw, stok, ui.get_f_modal_is_total());
            let harga_jual = parse_rp(ui.get_f_jual().as_str());
            let deskripsi = ui.get_f_deskripsi().trim().to_string();
            let link_beli = ui.get_f_link_beli().trim().to_string();
            let now = now_wib();

            let current_edit = editing_id.borrow().clone();
            let mut st = store.borrow_mut();

            let target_id = if let Some(ref eid) = current_edit {
                eid.clone()
            } else {
                let mut n = st.products.len() + 1;
                while st.products.iter().any(|p| p.id == format!("item-{n}")) { n += 1; }
                format!("item-{n}")
            };

            let mut fotos = Vec::new();
            for (idx, p) in pending.borrow_mut().drain(..).enumerate() {
                match save_pending_photo(p, &target_id, idx) {
                    Ok(rel) => fotos.push(rel),
                    Err(e) => ui.set_status(e.into()),
                }
            }
            let foto = fotos.first().cloned().unwrap_or_default();

            let msg = if let Some(eid) = current_edit {
                if let Some(item) = st.products.iter_mut().find(|p| p.id == eid) {
                    item.nama = nama; item.kategori = kategori; item.stok = stok;
                    item.harga_modal = harga_modal; item.harga_jual = harga_jual;
                    item.deskripsi = deskripsi; item.link_beli = link_beli;
                    item.foto = foto; item.fotos = fotos;
                    if item.created_at.is_empty() { item.created_at = now.clone(); }
                    item.updated_at = now;
                }
                "Perubahan item disimpan."
            } else {
                st.products.push(Product {
                    id: target_id, nama, kategori, stok, harga_modal, harga_jual,
                    deskripsi, link_beli, foto, fotos, created_at: now.clone(), updated_at: now,
                });
                "Item berhasil disimpan."
            };

            match save_store(&path, &st) {
                Ok(()) => {
                    reset_form(&ui, &editing_id, &pending);
                    refresh_ui(&ui, &st, None);
                    ui.set_status(msg.into());
                }
                Err(e) => ui.set_status(e.into()),
            }
        });
    }

    // Popup Catat Terjual (Edit harga transaksi, catatan, Lunas/Bon, salin nota WA)
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let selling_id = selling_id.clone();
        ui.on_open_sell(move |id| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let st = store.borrow();
            if let Some(p) = st.products.iter().find(|p| p.id == id.as_str()) {
                *selling_id.borrow_mut() = Some(p.id.clone());
                let is_dig = is_digital_category(&p.kategori);
                let unlimited = is_dig && p.stok == 0;
                ui.set_sell_title(p.nama.clone().into());
                ui.set_sell_max_stok(p.stok);
                ui.set_sell_unlimited(unlimited);
                ui.set_sell_is_digital(is_dig);
                ui.set_sell_qty("1".into());
                ui.set_sell_modal(fmt_rp(p.harga_modal).into());
                ui.set_sell_jual(fmt_rp(p.harga_jual).into());
                ui.set_sell_note("".into());
                ui.set_sell_is_bon(false);
                ui.set_sell_copy_wa(is_dig);
                ui.set_status("".into());
                ui.set_sell_open(true);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let selling_id = selling_id.clone();
        let editing_id = editing_id.clone();
        ui.on_confirm_sell(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let Some(id) = selling_id.borrow().clone() else { return; };
            let qty = parse_rp(ui.get_sell_qty().as_str());
            let o_modal = parse_rp(ui.get_sell_modal().as_str());
            let o_jual = parse_rp(ui.get_sell_jual().as_str());
            let note = ui.get_sell_note().to_string();
            let is_bon = ui.get_sell_is_bon();
            let copy_wa = ui.get_sell_copy_wa();
            let mut st = store.borrow_mut();
            match sell_qty_item(&mut st, &id, qty, o_modal, o_jual, note, is_bon) {
                Ok(rec) => {
                    let saved = save_store(&path, &st);
                    let mut msg = match saved {
                        Ok(()) => format!(
                            "Terjual {} unit{} ({}).",
                            rec.qty,
                            if rec.is_bon { " [BON]" } else { "" },
                            rec.item_nama
                        ),
                        Err(e) => e,
                    };
                    if copy_wa {
                        let txt = format_receipt_text(&rec);
                        if arboard::Clipboard::new().and_then(|mut cb| cb.set_text(txt)).is_ok() {
                            msg.push_str(" Nota WA disalin!");
                        }
                    }
                    *selling_id.borrow_mut() = None;
                    ui.set_sell_open(false);
                    refresh_ui(&ui, &st, editing_id.borrow().as_deref());
                    ui.set_status(msg.into());
                }
                Err(e) => ui.set_status(e.into()),
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let selling_id = selling_id.clone();
        ui.on_close_sell(move || {
            *selling_id.borrow_mut() = None;
            if let Some(ui) = ui_w.upgrade() { ui.set_sell_open(false); }
        });
    }

    // Preview Gambar Besar
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let preview_state = preview_state.clone();
        ui.on_open_preview(move |id, idx| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let st = store.borrow();
            if let Some(p) = st.products.iter().find(|p| p.id == id.as_str()) {
                let paths = p.all_fotos();
                if !paths.is_empty() {
                    let i = (idx.max(0) as usize).min(paths.len() - 1);
                    *preview_state.borrow_mut() = (p.nama.clone(), paths.clone(), i);
                    update_preview(&ui, &p.nama, &paths, i);
                }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let preview_state = preview_state.clone();
        ui.on_nav_preview(move |delta| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let mut ps = preview_state.borrow_mut();
            let len = ps.1.len();
            if len > 1 {
                let next = (ps.2 as isize + delta as isize).rem_euclid(len as isize) as usize;
                ps.2 = next;
                update_preview(&ui, &ps.0, &ps.1, next);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_close_preview(move || {
            if let Some(ui) = ui_w.upgrade() { ui.set_preview_open(false); }
        });
    }

    ui.run()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tabs_and_sales_history_filter() {
        assert!(is_digital_category("Pulsa"));
        assert!(is_digital_category("Token Listrik"));
        assert!(!is_digital_category("Barang"));
        let mut st = Store::default();
        st.products.push(Product {
            id: "1".into(), nama: "Baterai".into(), kategori: "Barang".into(),
            stok: 5, harga_modal: 2000, harga_jual: 3000,
            deskripsi: "".into(), link_beli: "".into(), foto: "".into(), fotos: vec![],
            created_at: "".into(), updated_at: "".into(),
        });
        let rec = sell_qty_item(&mut st, "1", 2, 0, 0, "".into(), false).unwrap();
        assert_eq!(rec.qty, 2);
        assert_eq!(st.sales.len(), 1);
        assert_eq!(st.total_untung_terjual, 2000);
    }
}
