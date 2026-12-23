# Audit TernaryCode pada 5c5fd2fa

Audit 23 Desember 2026 ini memakai commit `5c5fd2fa7634da1783f12255726c9c99970bc5e2` sebagai acuan. Nomor baris dalam [88 temuan utama](findings.json) merujuk pada versi tersebut. Perbaikan ada di direktori kerja. Setiap entri menjelaskan masalah dan tindakan koreksi. Sebagian temuan berasal dari penelusuran kode sehingga jumlah entri berbeda dari jumlah bug yang direproduksi lewat pengujian.

## Cakupan

[Alibaba Open Code Review](https://github.com/alibaba/open-code-review) v1.14.3 dijalankan dalam mode `delegation`. Untuk mencakup kode lama, seluruh pohon Git diperlakukan sebagai penambahan awal di salinan sementara dengan hash pohon identik. OCR memilih berkas dan aturan. Peninjauan dibagi menjadi 24 bagian, diperiksa oleh peninjau utama dan delapan sesi Astra 6.3 dengan tingkat penalaran high.

| Ukuran OCR | Hasil |
| --- | ---: |
| total_files | 237 |
| reviewed_files | 237 |
| skipped_files | 0 |
| coverage_rate | 100% |

[Daftar per berkas](coverage.tsv) mencakup seluruh 384 berkas terlacak. Dari 196.360 baris pada diff, 181.884 berada di berkas pilihan OCR. Angka 100% berlaku untuk pilihan itu. OCR mengecualikan 59 berkas biner, 83 berkas dengan ekstensi yang tidak didukung, dan 5 berkas berdasarkan aturan jalur bawaan. Pemeriksaan tambahan mencakup empat berkas uji Rust yang dikecualikan, installer Windows, konfigurasi Linux desktop dan entitlement macOS. Aset biner, dokumentasi, lisensi, lockfile, serta seluruh teks fixture tidak ditinjau satu per satu secara manual.

## Temuan dan perbaikan

| Prioritas | Jumlah | Contoh dampak dan perbaikan |
| --- | ---: | --- |
| Kritis | 0 | Tidak ada temuan yang diklasifikasikan kritis. |
| Tinggi | 36 | Penulis workspace kedua diblokir saat socket hilang. Penulisan otomatis dilindungi jika pemulihan JSON gagal. Persetujuan terminal diperiksa kembali terhadap proses dan prompt. Pembuatan worktree gagal secara eksplisit jika isolasi tidak tersedia. |
| Sedang | 48 | Pilihan PR mengikuti identitasnya saat refresh. Commit yang ditolak hook mempertahankan staging parsial. Draf, antrean dan kartu izin bisa dipakai pada panel pendek. Menu Inbox, Review, Automations dan Settings menyesuaikan ruang. |
| Rendah | 4 | Tabrakan nama berkas sementara, penghitung frame navigasi, lebar pencarian, serta petunjuk pemasangan tanpa JavaScript diperbaiki. |

Pada versi awal, percobaan lokal mengonfirmasi bahwa socket yang hilang dapat membuka penulis kedua saat lock masih aktif. Percobaan terpisah menunjukkan kegagalan backup bisa menimpa satu-satunya salinan JSON, target symlink berantai bisa salah, dan benturan nama berkas sementara bisa menghapus berkas milik proses lain. Lihat [uji instance Unix](../../tests/unix_instance.rs) dan [uji penyimpanan](../../crates/tc-core/src/persist.rs).

### Perubahan yang terlihat oleh pengguna

- [Penyimpanan](../../src/app.rs) memberi peringatan ketika berkas penting tidak bisa dikunci, dibaca atau dicadangkan. Periksa folder data dan mulai ulang aplikasi sebelum melanjutkan perubahan pada berkas tersebut.
- [Automations](../../src/automations.rs) mempertahankan jadwal yang dijeda saat **Save & test run** ditekan. Aktifkan jadwal secara terpisah untuk menjalankan tugas berulang. Setelah perintah selesai, pembaca menunggu hingga 500 milidetik untuk sisa keluaran proses turunan.
- [Worktree](../../src/worktree.rs) menghentikan setup jika salinan berbenturan, jalurnya tidak valid atau melewati direktori symlink. **Remove from List** hanya menghapus entri yang ditandai hilang dari daftar.
- [Chat](../../src/ui/chat_ui.rs) menyediakan tombol untuk beralih antara permintaan dan draf ketika panel terlalu pendek. Pertanyaan bertahap memerlukan seluruh jawaban. Pada macOS, [dikte](../../src/dictation.rs) menghentikan mikrofon saat dijeda dan menunggu hingga dua detik untuk hasil akhir.
- [Profil browser](../../src/web_profiles.rs) meminta konfirmasi sebelum membangun ulang halaman aktif yang terdampak. Pesan pembersihan data menyatakan permintaan sudah dikirim. Penyelesaian asinkron di mesin browser belum dikonfirmasi ke pengguna.

## Verifikasi

| Pemeriksaan | Hasil |
| --- | --- |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | Lulus di macOS |
| `cargo test --locked --workspace --no-fail-fast` | 709 tes unik lulus, 0 gagal, 8 diabaikan. Proses anak uji lock Unix dihitung sekali. |
| `cargo xwin clippy --locked --target x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings` | Lulus dari macOS |
| Tes relay | 5 lulus |
| [E2E macOS per skenario](e2e.tsv) | 186 skenario termasuk 28 skenario native chat, dengan 2.712 pemeriksaan dalam aplikasi dan 3 pemeriksaan tambahan dari skrip |
| Pemeriksaan statis | Sintaks shell, Python, JavaScript dan `git diff --check` lulus |

Rangkaian awal E2E mencatat 25 pemeriksaan gagal dalam enam skenario. Perbaikan pemulihan sesi diuji kembali pada `quit-restore-2`, `grid-resume-2` dan `grid-resume-3`. Tiga skenario Automations diperbarui untuk memeriksa status jadwal secara eksplisit setelah uji manual. Seleksi juga diperiksa sebelum penghapusan. `automations-full`, `automations-persist` dan `automations-fixes` kemudian lulus.

Skrip berjalan selama beberapa revisi build debug. Rekap memakai hasil terakhir per skenario, dengan 166 hasil dari rangkaian awal dan 20 dari pengujian terarah termasuk skenario baru. Pemeriksaan tambahan mencakup izin situs tersimpan, migrasi panel browser dan kecocokan isi prompt Antigravity. Pemeriksaan visual sampel mencakup Run Agent 720 × 440, kartu persetujuan pada panel terbelah, dan formulir Automations sempit.

## Batas verifikasi

- Clippy memeriksa target Windows dari macOS. Eksekusi installer, WebView2, dan pengelolaan proses Windows masih perlu diuji di Windows. Linux, termasuk GTK dan keyring, menunggu CI dan pengujian perangkat.
- Dikte menggunakan simulasi. Tes yang membutuhkan CLI asli, Keychain asli, relay daring, ekspor debug atau pengukuran performa tetap diabaikan. Skenario lokal memakai CLI pengganti dan keyring uji.
- Bila setup gagal setelah Git membuat worktree, direktori dan cabang bisa tetap ada. Periksa isinya sebelum dibersihkan. Setelah hook menolak commit, berkas baru dapat tetap bertanda `intent-to-add`.
- Hasil ini tidak menjamin semua kombinasi ukuran jendela, bahasa, perubahan bersamaan dan layanan eksternal bebas cacat.
