# Pengujian native chat di macOS

19–20 Desember 2026 WIB · build debug lokal · CLI dan akun asli

[Petunjuk menjalankan tes](native-chat-migration.md#live-verification-on-macos) menjelaskan cara mengulang pemeriksaan. Hasil di bawah merangkum percobaan terakhir yang relevan dengan masing-masing skenario desain. Sebagian tes berjalan sebelum perubahan terakhir pada label persetujuan. Setiap percobaan memakai proyek Git sementara sendiri.

**Claude Code** menolak pesan pertama karena token OAuth dicabut. Jalur login kedaluwarsa teramati. Seluruh kasus lain untuk Claude masih terblokir sampai login diperbarui. Tombol pemulihan login setelah perubahan kode belum terverifikasi.

| Skenario desain | Codex | Antigravity |
| --- | --- | --- |
| new | Pane native terbuka dan driver siap | Pane native terbuka dan driver siap |
| ask | Jawaban benar, termasuk isi acak dari file | Jawaban benar, termasuk isi acak dari file |
| clarify | Kartu pilihan muncul, klik diteruskan hingga ada balasan | Kartu pilihan muncul, klik diteruskan hingga ada balasan |
| plan | Setelah perbaikan, proposal Markdown menampilkan Edit plan dan Approve & run. Input revisi berhasil | Kartu tiga langkah, kedua tombol review dan input revisi lulus dua kali |
| attachments | Gambar dijatuhkan ke composer dan dikenali | Gambar dijatuhkan ke composer dan dikenali |
| commands | Menu slash, Escape dan tiga provider terlihat | Menu slash, Escape dan tiga provider terlihat |
| progress | Status berjalan dan pemanggilan alat teramati | Status berjalan dan pemanggilan alat teramati |
| queue | Steer diterima saat generasi berlangsung | Pesan masuk antrean lalu dijawab |
| paused | Setelah Stop, instruksi baru dijawab dengan benar di ID sesi yang sama | Setelah Stop, instruksi baru dijawab dengan benar di ID sesi yang sama |
| permission | Kartu izin dan tombolnya terverifikasi. Keputusan izin tidak diberikan | Kartu izin muncul. Keputusan izin tidak diberikan |
| changes | Agen membuat result.txt berisi 631 | Agen membuat result.txt berisi 631 |
| review | Fungsi yang salah di diff teridentifikasi | Review file hasil git diff lulus. Agen menemukan fungsi yang salah, hasil aktual 10 dan ekspektasi 21. Eksekusi Git oleh agen masih memerlukan izin |
| failure | Tes Python benar-benar gagal dan agen mengidentifikasi AssertionError | Kartu persetujuan muncul untuk python3 -m unittest test_total.py. Batas tunggu 150 detik terlewati tanpa keputusan |
| tools | Alat berhasil dan gagal tercatat | Pembacaan dan penyuntingan berhasil tercatat |
| report | Tabel dua kolom berisi 729 dan 648 | Tabel dua kolom berisi 729 dan 648 |
| branch | ID baru dan konteks lama bisa diingat | ID baru dan konteks lama bisa diingat |
| conflict | Editor mendeteksi konflik, draf lokal dan isi disk terpisah | Editor mendeteksi konflik, draf lokal dan isi disk terpisah |
| readonly | Mode Plan membaca isi acak tanpa mengubah file proyek | Mode Plan membaca isi acak tanpa mengubah file proyek |
| context | Konfirmasi pemadatan, ID sama dan konteks tetap ada | ID sama dan konteks tetap ada. Pemadatan belum dikonfirmasi provider |
| offline | Proses CLI idle dihentikan, tersambung kembali dan konteks pulih. Jaringan tidak diputus | Proses CLI idle dihentikan, tersambung kembali dan konteks pulih. Jaringan tidak diputus |
| limit | Dua akun sumber dengan kuota lima jam 100% memicu failover otomatis. Kartu batas pemakaian dan kartu kredit workspace habis terlihat | Belum mengalami limit |
| resume | Restart dan perpindahan akun manual mempertahankan ID sesi, draf dan konteks. Failover otomatis ke akun Codex lain mempertahankan ID sesi dan menghasilkan jawaban yang benar | Restart mempertahankan ID sesi, draf dan konteks. Pindah antarakun Agy dan failover dari Agy belum diuji |
| handoff | Ke Agy secara manual dengan draf dan konteks terjaga. Handoff otomatis saat limit juga berhasil | Ke Codex berhasil dengan sesi baru, draf dan konteks terjaga |
| login | Pemulihan login kedaluwarsa belum teruji | Pemulihan login kedaluwarsa belum teruji |
| model | Pilihan GPT-6.2-Astra dan Medium bertahan sampai balasan. Model tidak tersedia belum teruji | Pilihan Gemini 4 Hydrogen dan Medium bertahan sampai balasan. Model tidak tersedia belum teruji |

## Failover otomatis dengan akun yang sudah mencapai limit

Kedua akun sumber melaporkan penggunaan 100% untuk jendela lima jam sebelum pengujian. Setiap tes mengirim satu pesan dengan label acak, tanpa klik Switch atau Resume. Tes memeriksa peristiwa perpindahan otomatis, akun aktif di pane dan driver, balasan akhir yang memuat label, serta composer kosong.

| Tujuan dari Codex | Hasil | Waktu tunggu deteksi perpindahan |
| --- | --- | --- |
| Akun Codex lain | ID sesi tetap sama, 13 pemeriksaan lulus | 817 ms |
| Antigravity | Sesi baru dengan konteks pesan awal, dua kali 13 pemeriksaan lulus | 1.375 ms dan 1.072 ms |

Pada uji lintas provider, kartu kredit habis dari Codex ikut menampilkan model Agy setelah perpindahan. Setelah tes ini, tampilan diubah agar hanya memakai nama model yang tersimpan pada pesan. Uji ulang dengan akun yang sama mengonfirmasi label Gemini sudah hilang dari kartu Codex dan jawaban Agy tetap benar.

Waktu tunggu di atas belum mencakup waktu penyelesaian jawaban. Ketiga percobaan memicu limit pada pesan pertama. Kasus kuota habis saat alat sedang bekerja belum diuji.

## Catatan hasil

- Pada 10 percobaan tambahan, enam lulus, satu menemukan tombol review yang hilang di Codex dan lulus setelah diperbaiki, satu tertahan pada izin Agy, dan dua tidak mencapai limit. Keduanya mendapat jawaban normal dari akun sumber. Indikator lima jam terakhir menunjukkan 97% terpakai. Pengujian tidak menghabiskan sisa kuota dengan sengaja.
- Pengujian proposal memeriksa tampilan tombol dan mengetik revisi setelah Edit plan. Eksekusi melalui Approve & run dan keputusan izin perintah masih belum diuji.
- Tes pemulihan menggunakan label acak yang hanya disebutkan dalam percakapan. Pemeriksaan membandingkan identitas sesi sebelum dan sesudah restart atau perpindahan serta memeriksa isi draf sebelum mengirim pertanyaan berikutnya.
- Satu percobaan Agy menampilkan jawaban tetapi tetap berstatus berjalan sampai batas 60 detik. Pengulangan berhasil. Penyebab jeda pertama belum dipastikan.
- Dua akun tujuan Codex mencapai batas yang berbeda. Kedua percobaan itu belum membuktikan kelanjutan otomatis. Tes perpindahan manual yang berhasil menggunakan pasangan akun lain.
- Clippy lulus untuk macOS dan target Windows x64. Hasil runtime hanya berlaku untuk macOS. Suite berbasis CLI pengganti tidak dihitung dalam laporan ini.
