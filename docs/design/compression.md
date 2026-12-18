# Making files smaller: what we found and what to build

Written 2026-12-18, after the user's report: "i have zip a 6.01 gb file and the zip file size was the same 6.01 gb so our zip
feature is not working". Nothing here is built yet; the plan at the end is for the user to choose from.

## Why the zip stayed the same size

1. **"Paste as one .zip package" never compresses.** `paste_as_package` (crates/rf-app/src/ops.rs) zips at level 0, on purpose:
   it was made to copy many small files to a USB stick fast, and its zip is always as big as what went in. Its menu name says
   nothing about that, so it looks like a broken zip.
2. **A video cannot get smaller in any archive.** A video, a photo, an MP3 or a zip is already compressed by its own format.
   Measured on one video alone, every archive format came out the same size or a few bytes bigger. That is true of WinRAR, 7-Zip
   and Windows too.
3. The menu's **Compress** does compress (Deflate, level 5), and as well as Windows' own zip does.

The project the user pointed to, [create-zip](https://github.com/umeshkumar20540-oss/create-zip), has no code, only a README for a
browser tool (minimaxtools.com). It offers Store, Deflate and Maximum: the same Deflate, so its zips are no smaller than ours.

## Measurements

Copies of Windows' own files, on this PC (Intel Iris Xe laptop). The numbers say how much smaller the result is.

| Kind | Size | Store | Zip (ours, Windows) | Zip, maximum | 7z, normal | 7z, ultra | tar.zst 3 | tar.zst 19 |
|---|---|---|---|---|---|---|---|---|
| Text, documents | 56 MB | 0% | 93% (0.8 s) | 94% | 97% | 98% (11 s) | 96% (0.5 s) | 97% (70 s) |
| Programs (.dll) | 60 MB | 0% | 62% (1.2 s) | 62% | 78% | 79% (17 s) | 64% (0.5 s) | 73% (36 s) |
| Sound (.wav) | 20 MB | 0% | 35% | 36% | 60% | 60% (6 s) | 36% | 41% |
| Photos (.jpg) | 28 MB | 0% | 3% | 4% | 12% | 12% | 2% | 4% |
| Pictures (.png) | 30 MB | 0% | 2% | 2% | 30%* | 30%* | 9% | 9% |
| One video alone | 1.8 MB | 0% | 0% | 0% | 0% | 0% | — | — |

\* Some of the PNG files were duplicates. 7z and zstd pack a whole folder as one stream and store a repeated file once; zip
compresses each file alone. That also made a folder holding two copies of the same videos look 48% smaller in 7z.

**Re-encoding is what shrinks media.** A phone-like video (1080p H.264 at 16 Mbit/s, 68 MB):

| Way | Result | Smaller by | Time | Quality against the original |
|---|---|---|---|---|
| HEVC on the Intel graphics chip (Quick Sync) | 7.2 MB | 90% | 9 s | SSIM 0.984, PSNR 44 dB |
| HEVC on the processor (x265) | 6.7 MB | 91% | 52 s | — |
| AV1 on the processor (SVT-AV1) | 8.8 MB | 88% | 24 s | SSIM 0.987, PSNR 44.9 dB |

Above about 40 dB PSNR, people don't see a difference when watching. AV1 on the graphics chip isn't available on Iris Xe (only on
Intel Arc, recent NVIDIA and AMD).

Photos, 8 Windows wallpaper JPGs (6.9 MB): JPEG XL at visually lossless quality 2.8 MB (60%), WebP quality 85 1.7 MB (75%),
AVIF 0.8 MB (89%, quality not checked). 60 PNGs: lossless WebP is 40% smaller with every pixel the same.

**JPEG XL can also repack a JPEG with no loss at all**: about 20% smaller, and the original file comes back byte for byte
([JPEG XL overview](https://jpeg.org/jpegxl), [JPEG XL paper](https://arxiv.org/html/2506.05987v2),
[Google's benchmark](https://research.google/pubs/pub50095/): 22%). That isn't measured here: it needs libjxl's encoder, and our
`rf_jxl` encodes from pixels.

## What DS Explorer already has

- **Video to MP4 (H.264, HEVC, AV1)** through Windows' own Media Foundation, with the PC's hardware encoders and no ffmpeg
  (crates/rf-win/src/convert_video.rs). It's in Convert, so nobody finds it while zipping.
- **Pictures to WebP, AVIF, JPEG XL, PNG** and the other formats (crates/rf-convert).
- **7z, tar.zst, tar.gz** in the Create archive dialog, which also has the levels None / Fast / Normal / Highest.
- From the original project: treemap and disk usage, duplicate finder, bulk rename, folder compare, the "in use by" finder, OCR,
  tags, the folder organizer, the search index.

## The plan, to choose from

### A. Fix what the user ran into (small)

1. **Say what "Paste as one .zip package" does.** Rename it "Paste as one .zip package (not compressed, fast)", and have its
   finished card say "stored without compression". *Small.*
2. **Compress offers the smallest format too.** The Compress submenu gains "7z (smallest)" next to ZIP. Zip stays the default,
   since every PC opens it. *Small.*
3. **Tell before, not after.** Before a zip starts, look at what is in it. When most of it is video, photos or archives, the card
   says so up front: "This is mostly video: a zip will be about the same size. Make smaller instead?" *Small to medium.*

### B. "Make smaller", the feature Windows doesn't have (medium to big)

One command for files and folders. It does what actually shrinks each kind of file, shows the expected sizes first, and keeps the
originals until the user says to replace them:

| Kind | What it does | Expected |
|---|---|---|
| Videos | HEVC on the graphics chip when there is one (AV1 where supported), else on the processor | 80–90% smaller, looks the same |
| JPG photos | Choice: lossless JPEG XL (exact original back), or WebP/AVIF that looks the same | 20% exact, or 60–85% |
| PNG pictures | Lossless WebP | about 40%, every pixel the same |
| Sound (.wav) | FLAC (lossless) or M4A | about 50% exact, or 90% |
| Everything else | 7z | text 97%, programs 79% |

The parts exist already (the converter and the 7z writer). What's new is choosing per file, the estimate before starting, and the
"replace the originals" step. A real worry: a re-encoded video or photo is a new file. The originals must only go to the Recycle
Bin, and only after the user says so.

### C. Speed

- **Compressing on the graphics chip** (point B): 9 s instead of 52 s for HEVC.
- **zstd-in-zip**: zip method 93 compresses as fast as tar.zst. But File Explorer and older programs can't open such a zip, so
  only as a choice, not the default.
- Zip already compresses on all processor cores (pardeflate).

### D. Beyond Windows, other ideas

What people ask of File Explorer in 2026 is mostly speed, a customisable toolbar, the address bar taking dropped files, and a
better Properties window ([Neowin](https://www.neowin.net/news/top-10-features-and-changes-windows-11-users-want-for-file-explorer/),
[Windows Central](https://www.windowscentral.com/software-apps/file-explorer-feels-outdated-again-after-this-files-update),
[Microsoft forum](https://techcommunity.microsoft.com/discussions/windows11/windows-11-explorer-issues-are-seriously-making-power-users-consider-linux/4505677)).
DS Explorer already has most of it. Ideas not in the code yet:

- **Space saver**: the treemap's biggest folders with "Make smaller" on them: "Videos: 48 GB, could be 6 GB".
- **Smart folders**: a saved search shown as a folder ("photos from this month", "files over 1 GB").
- **Secure delete**: overwrite before deleting, for a file that must not come back (on an SSD only partly possible: to be said
  honestly).
- **Send to phone**: Nearby Share and Phone Link are there; one click from the list.

## Built (2026-12-18): A, then B

- **A.** "Paste as one .zip package" says "(not compressed, fast)", and its finished card says "stored without compression". The
  Compress menu's 7z says "(smallest)". ZIP and 7z from the Compress menu first look at up to 20,000 files of the selection: when
  at least 70% of 20 MB or more is videos, photos, music or archives, a question says a zip won't make them smaller and offers
  Make smaller (or Compress anyway).
- **B.** "Make smaller…" in the Compress menu (`crates/rf-app/src/shrink.rs`). It shows what the selection holds and about how
  small it gets, with a choice for videos and for photos, and for a folder: one .7z or a folder. Videos become MP4 (HEVC when
  the PC has an encoder for it, else H.264), JPEG photos WebP (quality 90, EXIF kept), BMP/TIFF PNG and WAV FLAC (both lossless).
  The rest is copied as it is. The originals are never touched. A converted file that isn't at least 10% smaller is dropped and the
  original is used instead. Packed, the files are gathered (hard links) in a working folder that is removed after the .7z is
  made; a stop or a failure removes whatever was half made.
- Left out on purpose: PNG (our converter has no lossless WebP, and a lossy one would change screenshots), MP3/M4A (lossy
  already), lossless JPEG XL (needs libjxl: ask first).

- **D, Space saver.** Disk usage has a third tab, "Space saver" (`crates/rf-app/src/disk_saver.rs`). For the folder shown, it
  gives about how much Make smaller would win, by kind, then its children with the most to win first, each with "Make smaller…".
  It's counted from the tree the page already has, on a background thread; the disk isn't read again.

- **D, secure delete.** Shift+right-click › "Secure delete…" (`rf_core::shred`, `crates/rf-app/src/secure_delete.rs`): one pass
  of random data, flushed, the file cut and renamed, then deleted; links are removed, never followed. It asks first and says what
  an SSD, a USB stick, shadow copies and backups may keep.
- **D, smart folders.** Right-click empty space in search results › "Pin this search to the sidebar". The pin is a Windows
  `search-ms:` link among the pinned paths (`rf_core::history::search_ms`); `FolderView::navigate` turns it back into the search.
  The search knows names, `ext:` and `kind:`, not size or date yet, so "files over 1 GB" needs those filters first.

- **C, zstd inside a zip.** Create archive › "ZIP method": Deflate (the default, opens everywhere) or Zstandard (method 93,
  `zipwrite::write_with`). The `zip` crate's `zstd` feature lets DS Explorer read such zips; File Explorer can't, the dialog says so.
- **D, send to phone.** Right-click › "Send to phone (QR code)…" (`crates/rf-app/src/phone_send.rs`, the `qrcodegen` crate): the files
  on this PC's network address behind a 128-bit secret link, shown as a QR code; the phone's browser downloads them. It listens on the
  Wi-Fi/Ethernet address only, serves only the listed files by number, and stops when its window closes or after 15 idle minutes.

## Still to decide

- Size and date words in the search (`size:>1GB`, `date:thismonth`), for smart folders like "files over 1 GB".
- B's photo choice: lossless JPEG XL needs libjxl (a C++ library, new dependency), or keep to WebP/AVIF, which we already have.
- Whether "Make smaller" is free or one of the paid features (docs/design/license.md).
