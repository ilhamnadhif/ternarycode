<p align="center">
  <img src="assets/icon_256.png" width="112" alt="Ikon TernaryCode">
</p>

<h1 align="center">TernaryCode</h1>

<p align="center">
  <b>Satu workspace native untuk semua project dan AI coding agent Anda.</b><br>
  Chat AI native, tab shell biasa, status setiap agent sekilas pandang, failover multi-akun dengan batas 5 jam &amp; mingguan yang asli, browser yang bisa dikendalikan agent, dan companion ponsel — ditulis dengan Rust untuk macOS, Windows, dan Linux.
</p>

<p align="center">
  <a href="https://github.com/ilhamnadhif/ternarycode/releases/latest"><img alt="Rilis terbaru" src="https://img.shields.io/github/v/release/ilhamnadhif/ternarycode?label=rilis&color=1f5fbf"></a>
  <a href="https://github.com/ilhamnadhif/ternarycode/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/ilhamnadhif/ternarycode/ci.yml?label=CI"></a>
  <img alt="Platform" src="https://img.shields.io/badge/macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-native-555">
  <a href="LICENSE"><img alt="Lisensi MIT" src="https://img.shields.io/badge/lisensi-MIT-555"></a>
</p>

<p align="center">
  <a href="https://ilhamnadhif.github.io/ternarycode/"><b>Website</b></a> ·
  <a href="#instalasi">Instalasi</a> ·
  <a href="#fitur">Fitur</a> ·
  <a href="#shortcut-keyboard">Shortcut</a> ·
  <a href="#kalau-ada-masalah">Kalau ada masalah</a> ·
  <a href="#build-dari-source">Build</a> ·
  <a href="README.md">English</a>
</p>

![Claude Code minta izin menjalankan perintah di storefront: chat native menampilkan permintaan dengan Reject dan Approve, sementara sidebar menandainya perlu perhatian](docs/screenshots/focus.png)

Menjalankan **Claude Code**, **Codex**, atau **Antigravity CLI (`agy`)** di banyak project biasanya berarti jendela terminal berserakan, logout-login ulang saat kuota akun habis, dan menebak agent mana yang sedang menunggu. TernaryCode menyatukan semua project, sesi, akun, dan halaman web dalam satu aplikasi native yang cepat.

Tanpa Electron dan tanpa server perantara: terbuka ~0,2 detik, CPU 0% saat diam, dan semua kredensial tetap di mesin Anda.

## Sorotan

- **Chat native dan tab shell.** Sesi AI, termasuk sesi anak dan automation AI yang berjalan di tab, terbuka di chat. Klik **+** untuk membuka shell biasa. Changes, Files, History, dan Browser terbuka di satu panel di sampingnya (`⇧⌘L`, `⇧⌘E` untuk memenuhi jendela).
- **Pantau status agent.** Sidebar menampilkan sesi yang berjalan, menunggu, selesai, atau gagal. Tekan `⌘J` untuk membuka sesi yang menunggu jawaban.
- **Akun tanpa repot logout.** Beberapa akun Claude Code dan Codex dengan login terpisah, pemakaian 5 jam dan mingguan asli dari server, dan failover 1-klik (atau otomatis) yang melanjutkan percakapan yang sama di akun berikutnya.
- **Browser yang bisa dikendalikan agent** — WebKit, WebView2, atau WebKitGTK — sementara Anda menonton, plus PDF, Word, PowerPoint, Excel, CSV, dan gambar di tempat.
- **Review lalu kirim.** Diff per run, per branch, atau per commit, draf pesan commit dari file yang dipilih, dan Commit & Push / pull request dengan satu tombol. Worktree memberi tiap agent branch sendiri.
- **Ponsel Anda** mengikuti chat agent lewat Wi-Fi: percakapan live, pertanyaan sebagai kartu dengan tombol, instruksi lanjutan, dan pindah akun.

## Instalasi

Unduh dari [rilis terbaru](https://github.com/ilhamnadhif/ternarycode/releases/latest):

| Sistem | File |
| --- | --- |
| macOS 12+ (Apple Silicon dan Intel) | installer di bawah, atau `TernaryCode-<versi>.dmg` |
| Windows 10 (1809)+, x64 | `…-windows-x64-setup.exe`, atau `…-windows-x64.zip` portabel |
| Debian, Ubuntu, Mint | `…-linux-amd64.deb` (`-arm64.deb` di ARM) |
| Fedora, RHEL, openSUSE | `…-linux-x86_64.rpm` (`-aarch64.rpm`) |
| Linux apa pun | `…-linux-x86_64.AppImage` atau `.tar.gz` (`-aarch64` di ARM) |

**macOS**, di Terminal:

```sh
curl -fsSL https://raw.githubusercontent.com/ilhamnadhif/ternarycode/main/scripts/install.sh | bash
```

Installer memeriksa SHA-256 dan tanda tangan unduhan, lalu memasangnya di `/Applications`.

> [!IMPORTANT]
> Build belum di-notarize atau ditandatangani. Di macOS, `.dmg` dari browser diblokir: pakai installer di atas atau **System Settings → Privacy & Security → Open Anyway**. Di Windows, SmartScreen bertanya sekali: **More info → Run anyway**.

Di Linux, TernaryCode butuh OpenGL (renderer software juga bisa) dan glibc 2.28+; Browser butuh WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`).

TernaryCode memperbarui dirinya sendiri (`.deb`, `.rpm`, dan `.zip` portabel lewat paket baru).

## Mulai cepat

1. **Tambah project**: **+** di sidebar, jatuhkan folder ke jendela, atau jalankan `ternarycode .` di terminal mana pun. Proyek tanpa tab menampilkan **Run agent**, **Open terminal** dan **Recent sessions**. Tutup tab terakhir untuk kembali ke halaman ini. Terminal yang menjalankan CLI secara manual tetap memakai ikon terminal.
2. **Jalankan agent** (`⇧⌘A`). Pilih Claude Code, Codex, Antigravity, OpenCode, atau GitHub Copilot di kolom chat. Saat berganti provider, tab, pesan, dan draf tetap terlihat. Setiap provider memulai sesinya sendiri. Pesan berikutnya menyertakan konteks terbaru kecuali Anda menutup pemberitahuan alih konteks. OpenCode dan Copilot memakai login CLI masing-masing. Buka **Sessions** untuk melanjutkan percakapan.
3. **Jawab di tempat ia bertanya**: Approve atau Reject di pane, atau `⌘J` ke agent berikutnya yang menunggu.
4. **Tambahkan akun lain** (opsional): **Settings → Accounts → Add account**, login sekali per akun, geser untuk mengatur urutan failover.

## Fitur

### Sesi paralel

Tombol **Agents** di samping pencarian menampilkan jumlah agen yang berjalan. Jika tidak ada yang berjalan, tombol menampilkan jumlah tugas yang menunggu atau total riwayat. Pilih tugas di **Active** atau **History** untuk membaca detailnya. Gunakan **Settings → Appearance → Sidebar → Session rows** untuk beralih antara **Detail** dan **Compact**.

| Jenis | Cara pakai |
| --- | --- |
| **Session** | Percakapan utama. Klik panah di kiri untuk menampilkan atau menyembunyikan sesi terkait. |
| **Subagent** | Agent internal provider. Buka baris tugas di chat untuk melihat status terakhir yang dilaporkan. |
| **Delegated agent** | Minta agent utama mendelegasikan tugas. Branch dan sesi anak tidak bisa membuka subagent TernaryCode. Klik tugas di chat utama untuk melihat aktivitas, tanya jawab, dan laporan. |
| **Branch Session** | Setelah giliran chat utama selesai, pilih **New branch session**. Cabang hanya satu tingkat. Pesan pertama membawa cuplikan konteks tanpa draf. Percakapan berjalan sendiri di folder yang sama. |
| **Worktree** | Pilih **New Worktree…** pada proyek Git. Isi **Name**, pilih cabang asal di **From**, lalu klik **Create worktree**. Pilih agen di composer chat yang terbuka. |

Chat utama bisa langsung memakai workflow bawaan seperti Ultracode di Claude Code jika CLI dan akun mendukungnya. Selama tugas bawaan berjalan, agen utama perlu menunggu sebelum membuat penugasan TernaryCode baru. Panel **Agents** menampilkan workflow dan tugas yang dilaporkan Claude. Jika Claude hanya mengirim ringkasan, jumlah agen di dalamnya tidak diketahui. [Cara kerja dan batas pemantauan](docs/skenario-subagen.md)

Di desktop, buka detail tugas untuk melihat progres atau membuka chat anak. Minta agen utama menjeda atau melanjutkan antrean. Di Companion, detail tugas hanya bisa dibaca. Sesi utama menjawab pertanyaan berdasarkan konteks dan meminta keputusan Anda di chat utama jika diperlukan. Anda tetap meninjau permintaan izin dari sesi utama. Menutup atau membersihkan chat utama dengan `/clear` juga menutup tugas yang terikat padanya. Anda bisa menghentikan atau melanjutkan branch dari tabnya. Klik kanan sesi dan pilih **New branch session** untuk membuka cabang secara manual. Hanya Anda yang dapat mengelola cabang dan mengirim pesan ke sana. Draf, lampiran, dan antrean Anda tetap terlindungi.

Setiap chat menyimpan hingga 64 catatan lokal dan 64 tugas terbaru. Saat aplikasi dibuka kembali, peringatan kuota lama tampil ringkas di pesan asal. Catatan yang kehilangan kaitan dengan pesan asal bisa dibaca di **Sessions → Earlier notices**. Tugas yang masih berjalan saat aplikasi ditutup ditandai terputus sampai ada pembaruan dari agen.

**Gunakan delegasi hanya di proyek tepercaya.** Dengan mode otomatis, audit Codex yang hanya membaca berkas memakai folder saat ini. Tugas yang dapat menulis di proyek Git memakai worktree terpisah dari commit terakhir. Di luar Git, penulis berbagi folder dan berjalan bergiliran. Panel **Agents** menampilkan lokasi kerja tiap tugas. Laporan selesai belum berarti perubahan sudah digabung. Sesi anak native mengikuti batas izin sesi utama tanpa kartu izin tersendiri. Jika provider meminta akses tambahan, tugas berhenti dan sesi utama menerima laporan kegagalan. Sesi anak hanya bisa dipantau. Sampaikan instruksi lanjutan dan keputusan lewat agen utama. [Alur kerja dan anggaran](docs/terminal-agents.md#isolated-assignments-and-workflows).

Pilih tugas di **Agents** dan gunakan panah untuk berpindah antarlaporan. Ringkasan tugas tetap terlihat saat Anda menggulir riwayat aktivitas. Atur jumlah tugas paralel, batas biaya harian dan pemulihan setelah aplikasi ditutup di **Settings → General → Delegated agents**. Pemulihan otomatis perlu diaktifkan juga pada tiap tugas yang aman diulang.

Gunakan [pratinjau dan templat](docs/terminal-agents.md#preview-and-templates) untuk memeriksa pilihan model dan perkiraan pemakaian sebelum agen dijalankan. Setelah perubahan di-commit, pilih **Merge into… → Test before merging** untuk menguji hasil gabungan di checkout sementara. Jalankan hanya kode tepercaya.

Gunakan `agent_providers` untuk memeriksa CLI yang terpasang, cakupan profil, dan pengaturan sesi anak. Sebelum membuka sesi, gunakan `agent_models` untuk mencocokkan perintah CLI, konfigurasi MCP, dukungan tool pada model, dan pilihan effort dengan tugasnya. Dukungan yang belum diketahui bukan bukti bahwa tool bisa digunakan. Anak bisa bertanya lewat `agent_ask`; induk melihat pertanyaan lewat `agent_status` dan membalas lewat `agent_answer` tanpa berpindah tab.

Coba minta ke agent utama: **“Pakai `agent_spawn` TernaryCode untuk membuat tiga video dengan tiga sesi Claude Code, model Sonnet dan effort high. Pakai folder output berbeda. Pantau limit dan laporkan hasilnya.”** Pilih tugas di **Agents** untuk menyalin lokasi worktree. Periksa perubahan di sana sebelum menggabungkannya.

Cari ID model lewat pemilih model di chat atau `agent_models`. Untuk membuka sesi kosong, panggil `agent_spawn` tanpa `prompt`. Induk bisa memantau lewat `agent_status`, mengirim tugas lanjutan lewat `agent_send`, membuka chat anak lewat `agent_focus`, dan menutupnya lewat `agent_close`. Anak mengirim hasil dengan `agent_report`. Setelah restart, hierarki dipulihkan dan sesi anak bisa dilanjutkan jika ID percakapannya diketahui. [Contoh perintah dan batasan](docs/terminal-agents.md).

Setiap chat utama bisa menjalankan hingga delapan tugas terkelola sekaligus. Laporan yang selesai tetap ada di **Agents** tanpa memakai slot. Batas bawaan untuk seluruh aplikasi juga delapan. Ubah di **Settings → General → Delegated agents → Parallel tasks**.

Pilih **Edit** pada prompt dalam antrean untuk mengubah teks, gambar atau berkas di kotak pesan utama. Simpan untuk mempertahankan urutan atau batalkan untuk mempertahankan pesan asli. Draf sebelumnya akan kembali.

### Workspace

![Changes di samping pane kerja: file yang diubah run ini, diff per hunk, dan draf pesan commit dari file yang dipilih](docs/screenshots/changes.png)

- **Sidebar**: Search (`⌘K` mencari apa saja), Automations, lalu project Anda dengan urutan yang Anda pilih (`⌥⌘↑` / `⌥⌘↓`, `⌘1`–`⌘9`). Project terpilih menampilkan sesi dan worktree-nya.
- **Active** menampilkan jumlah sesi yang berjalan, hasil yang belum dibaca, permintaan masukan, dan kegagalan. Klik angkanya untuk membuka satu sesi atau memilih dari daftar aktivitas terbaru. Urutan folder di setiap grup tetap sama.
- **Pane** menampilkan agent, status, timer, dan akun. Pertanyaan dan hasil agent muncul di sidebar. Batas pemakaian, error, dan tombol melanjutkan sesi tetap di chat.
- **Panel kanan**: **Changes** (run ini, branch, commit terakhir), **Files** (tree dan editor dengan language server), **History** (commit, pull request, fetch), **Browser**. `⇧⌘E` memenuhi jendela; `⌥⌘Z` (Zen) memfokuskan area kerja.
- **Command palette** (`⌘K`): project, sesi (live dan yang bisa dilanjutkan), file, output setiap pane, dan semua perintah.

### Dari terminal ke editor

- Arahkan mouse ke path untuk melihat gambar atau cuplikan kode. `Cmd+klik` membuka file, `Cmd+Option+klik` membukanya di samping terminal. Di Windows dan Linux gunakan `Ctrl` dan `Alt`. Klik kanan untuk melihat aksi lain; tahan Shift jika aplikasi terminal menangkap mouse.
- Gunakan `src/app.rs:120:15`, `src/app.rs#L120-L145`, atau `[Preview](assets/hero banner.png)`. Untuk nama dengan spasi di tengah kalimat, pakai tanda kutip. Di viewer gambar, pilih **Set before**, pindah gambar, lalu **Compare**.
- Tekan `Shift+F12` untuk mencari pemakaian, `F12` untuk definisi, `Option+F12` (`Alt+F12`) untuk preview. Klik jumlah referensi di samping fungsi, atau klik kanan untuk melihat pemanggil dan fungsi yang dipanggil. **Text matches** hanya mencocokkan nama. Pada mode on-demand, gunakan satu perintah bahasa untuk memulai server.
- **Split Editor** membuka dua file berdampingan. Klik panel yang ingin diedit. Setiap file punya posisi kursor dan riwayat undo sendiri. Gunakan **Fold code** dan **Git Blame** sambil mengedit. Buka panah pada hasil panggilan masuk atau keluar untuk menelusuri tingkat berikutnya.
- **Analyze impact…** merangkum referensi, file tes, dan error yang diketahui secara lokal tanpa membuka sesi agent.
- **Local History** menyimpan salinan versi sebelumnya di `local-history.json` dalam folder data aplikasi. Batasnya 48 versi atau 4 MiB untuk seluruh project, maksimum 512 KiB per versi. Draf yang belum disimpan hanya ada di memori. **Restore to editor** memuat versi ke editor, lalu Anda dapat menyimpannya ke disk. Gunakan **Clear file history** untuk menghapus riwayat file.
- `Alt+Shift+L` mengedit semua kemunculan dan `Esc` menghentikan pengeditan serentak. Preview SQLite memerlukan `sqlite3` dan hanya membaca hingga 100 baris per tabel.

### Review dan statistik

Buka **History → CI/CD** untuk memantau GitHub Actions atau pipeline GitLab. Di macOS dengan Homebrew, pilih **Install gh** atau **Install glab** jika diperlukan. Di sistem lain, buka panduan instalasi. Pilih **Sign in to GitHub** atau **Sign in to GitLab** sesuai repositori. Ikuti petunjuk di terminal baru dan setujui login di layanan terkait. History memuat ulang data saat perintah selesai. Gunakan **Check again** jika Anda login di tempat lain. Pilih salah satu dari 30 eksekusi terbaru untuk melihat hingga 500 job dan membuka log job di situs penyedia. Panel hanya baca ini diperbarui setiap 12 detik selama ada pekerjaan aktif dan setiap menit saat idle, selama panel terlihat.

Tandai file yang sudah diperiksa dengan ikon centang di bagian atas diff. Tanda berlaku untuk perbandingan saat ini dan dihapus saat data dimuat ulang. Klik baris untuk berkomentar. Salin semua komentar beserta file, nomor baris, dan cuplikan kode, atau kirim ke agen aktif. PR yang memiliki komentar menyediakan **Copy review prompt**.

**Settings → Analytics** merangkum tugas yang didelegasikan per hari lokal dan provider selama maksimal 30 hari. Persentase keberhasilan dihitung dari laporan sukses di antara tugas yang mencapai status akhir. Percobaan ulang dihitung satu kali saat selesai. Tanda plus pada biaya berarti masih ada token yang belum memiliki harga. Tarif perkiraan per sejuta token untuk tugas berikutnya dapat diatur di General. Gunakan tagihan provider untuk melihat biaya aktual.

### Akun dan pemakaian

Aktifkan **Protect API key** di akun Codex atau Claude Code untuk menyimpan kunci di keyring sistem. Jika CLI 1Password sudah terpasang dan sudah login, referensi seperti `op://Private/Service/API key` juga bisa dipakai. Pengaturan menyimpan referensinya. Hanya chat native yang membacanya saat diluncurkan. Proses provider menerima kunci lewat variabel lingkungan, jadi gunakan preset tepercaya. Terminal dan automation tidak membaca kunci dari referensi ini. Kunci lama di pengaturan tetap seperti semula sampai perlindungan diaktifkan dan akun disimpan. Variabel tambahan di Extra environment tetap berupa teks biasa.

![Settings → Accounts: akun sesuai urutan failover dengan pemakaian 5 jam dan mingguan, kebijakan batas, dan kejadian terbaru](docs/screenshots/accounts.png)

- Daftarkan beberapa akun **Claude Code** dan **Codex**; masing-masing punya folder login sendiri (`CLAUDE_CONFIG_DIR` / `CODEX_HOME`).
- Di **Settings → Accounts**, pilih tab provider untuk melihat dan mengurutkan akunnya. **All** menampilkan urutan failover lintas provider. **Add account**, **Switching**, dan **Activity** tetap di atas daftar. Jika perpindahan otomatis aktif, laporan baru dari provider yang menunjukkan pemakaian 100% dan waktu reset yang akan datang bisa memicu perpindahan saat agent di tab aktif sudah berhenti bekerja dan kolom input kosong. Aplikasi memprioritaskan akun dari provider yang sama.
- Bilah atas menampilkan pemakaian 5 jam dan mingguan untuk akun aktif jika datanya tersedia. Paket dengan periode lain tetap memakai periode aslinya. Untuk beberapa kelompok model, setiap periode menampilkan persentase tertinggi. Klik indikator untuk melihat rincian dan waktu reset.
- **Resume on** melanjutkan percakapan Claude Code atau Codex dengan akun lain dari provider yang sama. Jika riwayat hilang atau bertentangan, perpindahan dijeda agar kedua salinan tetap utuh. Chat yang dibuka kembali mungkin menunggu instruksi berikutnya.
- **Hand off to** memulai chat baru di provider lain. Di **Switching**, opsi **Fall back to another provider** mengizinkan aplikasi mengirim tugas dan ringkasan percakapan terbaru melalui berkas Markdown ketika tidak ada akun cadangan yang siap di provider yang sama. Antigravity menggunakan login perangkat yang aktif.
- Periksa **Activity → Recent events** untuk melihat deteksi limit, permintaan pindah, dan apakah CLI tujuan sudah berjalan. Kredit workspace Codex bisa habis meski kuota 5 jam atau mingguan masih tersedia.

### Automation terjadwal

Di **Automations → New automation**, pilih project, agent, dan akun. Buka **Model** untuk mencari model di katalog akun itu. Pilih tingkat penalaran jika model menyediakannya. Gunakan pilihan default untuk tugas yang mengikuti konfigurasi CLI. Pilih ID model dan akun tertentu jika ingin konfigurasi yang konsisten.

Mode Live dan Background memakai pilihan yang tersimpan. Jika model dipilih, perpindahan akun otomatis tetap di provider yang sama. Hak akses model bisa berbeda antar-akun. **Save & test run** langsung menjalankan tugas satu kali. Jadwal baru tetap dijeda sampai kamu mengaktifkannya.

### Browser dan dokumen

![Halaman login project di panel Browser, di samping Claude Code yang minta izin menjalankan tes](docs/screenshots/browser.png)

- Tautan web di chat, terminal, dan web pendamping terbuka di panel **Browser** proyek di desktop. Setelan browser untuk program shell hanya berlaku saat program tersebut meminta browser.
- Web view native yang dikendalikan agent lewat tool MCP (navigasi, klik, ketik, baca, screenshot) sementara Anda menonton; ambil alih kapan saja.
- Notebook Jupyter (`.ipynb`, hingga 8 MiB) langsung terbuka dalam bentuk sel. Klik kode atau klik dua kali Markdown untuk mengedit. Tekan **Esc** untuk melihat hasilnya dan **Ctrl/⌘ S** untuk menyimpan. Anda bisa menambah, memindahkan, menduplikasi, mengubah tipe, menghapus, mencari, serta membatalkan dan mengulangi edit sel. Bagian dan output dapat dilipat. Output lama berupa teks, PNG, atau JPEG tetap tersimpan sampai Anda menghapusnya atau menjalankan ulang sel.
- **Shift+Enter** menjalankan sel Python yang dipilih. **Run all** berhenti pada error pertama. Setiap tab memakai proses Python 3 lokal yang menyimpan variabel sampai Anda menghentikannya atau menutup tab. Membuka file tidak menjalankan kode. Konfirmasi hanya kode tepercaya karena kode dapat mengakses file dan jaringan Anda. Interpreter lokal ini belum mendukung runtime cloud Colab, perintah magic, atau widget interaktif.
- Panel Files menampilkan PDF, Word, PowerPoint, Excel, OpenDocument, RTF, tabel, dan gambar. Pratinjau Office lama dan OpenDocument berfokus pada teks. ZIP menampilkan daftar isi, sedangkan iWork menggunakan pratinjau bawaan jika tersedia. Gunakan aplikasi default untuk tampilan asli.
- Pilih **Fit page** atau **Fit width** untuk PDF, **Fit slide** untuk presentasi, **Full width** untuk dokumen teks, **Fit columns** untuk tabel, dan **1:1** untuk gambar. Skala **Fit columns** minimal 67% agar teks tetap terbaca. Geser ke samping untuk tabel yang sangat lebar. Klik persentase zoom untuk kembali ke 100% di dokumen, editor kode, dan pratinjau terstruktur.

### Ponsel

Nyalakan **Settings → Phone**, pindai kode QR, dan ikuti setiap agent dari ponsel di Wi-Fi yang sama (atau tunnel Anda sendiri): output live, instruksi lanjutan, dan pindah akun. Pertanyaan, permintaan izin, dan plan dari chat Codex, Claude Code, atau Antigravity muncul sebagai kartu interaktif. TernaryCode memeriksa bahwa permintaan masih berlaku sebelum menerapkan jawaban Anda. Setiap ponsel mendapat token sendiri yang bisa dicabut.

Setelah memperbarui TernaryCode di komputer, muat ulang Companion di ponsel. Buka **Projects** untuk mencari sesi berdasarkan status atau **Settings → Accounts** untuk memeriksa kuota. Di **Live**, pilih provider, akun, model, effort, dan izin. Buka **Agents** di chat utama untuk memantau tugas subagen dan membaca laporannya.

Gunakan **Queue** untuk mengedit pesan dalam antrean beserta lampirannya. Jika provider mendukung **Steer**, Anda bisa mengirim pesan itu ke proses yang sedang berjalan. Ketuk gambar atau file yang dibagikan untuk melihat pratinjau, atau gunakan tombol unduh untuk menyimpannya di ponsel. Batas unduhan untuk format yang didukung adalah 12 MiB per file.

**Perangkat yang dipasangkan bisa melihat dan mengedit teks chat yang belum dikirim.** Draf disinkronkan per sesi, termasuk saat koneksi pulih. Jika kedua perangkat mengubah teks, periksa kedua versi sebelum memilih. Lampiran tetap di perangkat asal hingga dikirim. Input shell dan sesi cabang hanya baca tidak ikut disinkronkan. Pasangkan hanya perangkat yang Anda percaya.

## Shortcut keyboard

Di Windows dan Linux, `⌘` adalah `Ctrl+Shift` (`⌥` tetap `Alt`). `Ctrl+C` tetap tersedia untuk perintah shell. Command palette (`⌘K`) berisi semuanya.

| macOS | Windows, Linux | |
| --- | --- | --- |
| `⌘K` · `⌘P` | `Ctrl+Shift+K` · `Ctrl+Shift+P` | command palette · pindah project |
| `⌘J` · `⇧⌘J` | `Ctrl+Shift+J` · `Ctrl+Alt+J` | agent berikutnya yang menunggu · kembali |
| `⇧⌘A` | `Ctrl+Shift+A` | jalankan agent |
| `⇧⌘R` · `⌘E` · `⇧⌘B` | `Ctrl+Shift+R` · `Ctrl+Shift+Y` · `Ctrl+Shift+Alt+B` | Changes · Files · Browser |
| `⇧⌘L` · `⇧⌘E` | `Ctrl+Shift+L` · `Ctrl+Alt+E` | tampilkan/sembunyikan panel · penuhi jendela |
| `⇧⌘C` | `Ctrl+Shift+Alt+C` | commit, push & pull request |
| `⌘T` · `⌘W` | `Ctrl+Shift+T` · `Ctrl+Shift+W` | tab baru · tutup pane |
| `⌘D` · `⇧⌘D` | `Ctrl+Shift+D` · `Ctrl+Shift+E` | belah kanan · bawah |
| `⌘F` · `⇧⌘F` | `Ctrl+Shift+F` · `Ctrl+Shift+G` | cari · di semua pane |
| `⌘B` · `⌥⌘Z` | `Ctrl+Shift+B` · `Ctrl+Alt+Z` | sidebar · Zen |
| `⌘1`–`⌘9` · `⌥⌘↑` `⌥⌘↓` | `Ctrl+Shift+1`–`9` · `Ctrl+Alt+↑` `↓` | project 1–9 · pindahkan project |

## Kalau ada masalah

- **Pane agent bertuliskan *Not connected*.** Agent dijalankan manual tanpa hook: klik untuk menghubungkan, pakai **Run agent**, atau pasang hook di **Settings → Agents**.
- **Windows: "running scripts is disabled".** Jalankan `Set-ExecutionPolicy -Scope CurrentUser RemoteSigned` sekali, atau pasang PowerShell 7 (`winget install Microsoft.PowerShell`).
- **Linux: jendela tetap kosong.** Periksa OpenGL; `LIBGL_ALWAYS_SOFTWARE=1 ternarycode` memakai renderer software Mesa.
- Lainnya: [buka issue](https://github.com/ilhamnadhif/ternarycode/issues) dengan versi, sistem, dan langkah-langkahnya.

## Privasi

Tanpa akun cloud, tanpa telemetri. TernaryCode hanya memeriksa GitHub untuk pembaruan aplikasi (opsional); pull request lewat `gh` / `glab` milik Anda sendiri; companion ponsel tetap di jaringan Anda (atau tunnel Anda sendiri) dengan token per perangkat yang bisa dicabut dan rahasia disensor dari yang dialirkan. Pengaturan dan folder akun ada di `~/Library/Application Support/ternarycode` (macOS), `%APPDATA%\ternarycode` (Windows), atau `~/.local/share/ternarycode` (Linux).

## Build dari source

```sh
cargo build --release       # ternarycode dan ternarycode-hook, berdampingan
./target/release/ternarycode
```

Sebelum pull request, jalankan: `cargo clippy --locked --workspace --all-targets -- -D warnings` dan `cargo test --locked --workspace` (plus `scripts/e2e.sh` di macOS). Kode diformat manual: jangan jalankan `cargo fmt` untuk seluruh file.

Dibangun dengan [egui](https://github.com/emilk/egui), [alacritty_terminal](https://github.com/alacritty/alacritty), dan [wry](https://github.com/tauri-apps/wry). Font: Inter dan JetBrains Mono (SIL OFL 1.1), ikon Phosphor (MIT).

TernaryCode adalah bagian dari keluarga Ternary bersama [TernaryGrid](https://github.com/ilhamnadhif/ternarygrid) (SQL), [TernaryWire](https://github.com/ilhamnadhif/ternarywire) (API), dan [TernaryShell](https://github.com/ilhamnadhif/ternaryshell) (SSH).

## Lisensi

MIT.
