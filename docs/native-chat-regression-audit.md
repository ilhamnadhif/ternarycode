# Audit regresi setelah migrasi chat

21 Desember 2026 · macOS · build debug lokal 0.3.80

## Hasil keseluruhan

- Rust melaporkan 666 tes lulus dan 8 diabaikan. Clippy macOS dan pemeriksaan silang Windows lulus dengan peringatan sebagai error. Lima tes relay lulus.
- Sebanyak 170 skenario desktop memiliki hasil lulus dengan total 2.237 pemeriksaan. Angka ini menghitung satu hasil terakhir per nama skenario dari beberapa putaran dan pengujian ulang terarah. Sebagian skenario dijalankan sebelum perubahan terakhir.
- Di dalamnya ada 17 skenario chat native, 16 skenario failover, 7 skenario kuota otomatis, 8 skenario automation dan 3 skenario web pendamping.
- Pada putaran terakhir `native-chat`, skenario `native-chat-limit-late` sempat gagal saat menunggu chat siap dan kolom pesan muncul. Pengujian terpisah lulus 14 pemeriksaan. Penyebab kegagalan sesekali itu belum terkonfirmasi.
- Runtime Windows dan Linux serta rangkaian opsional yang memakai akun asli untuk automation dan persetujuan jarak jauh belum diuji dalam audit ini.

## Pengujian dengan akun asli

| Alur | Hasil yang diamati |
| --- | --- |
| Codex ke akun Codex lain | 17 pemeriksaan lulus. Workspace sumber kehabisan kredit pada permintaan pertama. Aplikasi mendeteksi perpindahan dalam 799 ms, mempertahankan ID sesi dan GPT-6.3-Astra High, lalu menerima jawaban yang memuat penanda proyek. |
| Inbox dengan Codex | 18 pemeriksaan lulus. Pesan dari tab latar masuk ke Inbox. Membukanya memfokuskan percakapan yang tepat dan mengosongkan antrean. |
| Overview dengan Codex | 23 pemeriksaan lulus. Pencarian penanda proyek melalui alat berhasil. Tile chat dan shell menampilkan konten masing-masing dan bisa dibuka kembali. |
| Antigravity | 6 pemeriksaan lulus untuk koneksi, identitas profil dan jawaban sederhana. |

Angka waktu berasal dari satu percobaan. Limit saat alat sedang mengubah file belum diuji dengan akun asli. Pengujian langsung Claude Code masih terhalang token OAuth yang dicabut. [Catatan pengujian sebelumnya](native-chat-live-results.md) memuat cakupan sesi langsung lainnya.

## Jalur yang diperiksa di aplikasi

Skenario otomatis menjalankan aplikasi desktop dengan direktori proyek, profil, dan keyring uji. Tes chat menggunakan proses lokal yang berbicara melalui protokol masing-masing provider. Hasilnya memeriksa perilaku aplikasi saat menerima peristiwa tertentu. Ketersediaan layanan dan kuota asli perlu diperiksa secara terpisah.

| Perintah dari root repositori | Perilaku yang diperiksa |
| --- | --- |
| `bash scripts/e2e.sh native-chat` | Chat, editor, antrean, lampiran, izin, pertanyaan, Inbox, Overview, pencarian, sesi anak, worktree, impor, restart, dan kondisi akun tujuan tanpa model yang dipilih. |
| `bash scripts/e2e.sh usage-auto` | Kuota 5 jam, mingguan, bulanan, kredit, hook yang terlambat, draf dan pengaktifan Auto. Pemakaian akun bersama tidak boleh memotong giliran yang masih berjalan. |
| `bash scripts/e2e.sh failover` | Resume Codex dan Claude, enam arah handoff antarprovider, riwayat konflik, larangan lintas provider, draf, dan pemulihan saat proses pengganti berhenti sebelum siap. |
| `bash scripts/e2e.sh usage-switch` | Pergantian login perangkat Antigravity, termasuk login tidak tersedia dan pemeliharaan draf. |
| `bash scripts/e2e.sh companion-web` | Chat, tautan web di browser internal, status sesi, dan interaksi melalui web pendamping. |
| `bash scripts/e2e.sh automations-model` | Profil, model, dan effort diterima melalui permintaan chat live dan argumen CLI untuk eksekusi latar. |
| `bash scripts/e2e.sh` | Suite standar, termasuk shell, navigasi proyek, file, editor, LSP, browser, Git, pairing, relay, pengaturan, dan automation. |

Jalankan skenario UI secara bergantian karena aplikasi memakai fokus jendela dan clipboard. Uji failover Antigravity antarlogin otomatis dibatasi oleh satu login perangkat aktif. Draf disimpan di aplikasi dan tidak ikut dalam permintaan otomatis atau dokumen handoff. Jika proses pengganti pada failover otomatis di provider yang sama keluar sebelum siap, aplikasi kembali ke akun asal tanpa mengirim ulang tugas. Jika sesi sudah siap dan tugas mulai berjalan, pemulihan ini tidak dijalankan untuk menghindari eksekusi ganda.
