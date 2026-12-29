# Subagen TernaryCode saat effort dan cara delegasi berbeda

## Apa yang terlihat di panel agen

[Orca](https://orca.dev/docs/agents/native-chat) menampilkan aktivitas agen dari chat terstruktur. [Tampilan workflow Orca](https://github.com/stablyai/orca/pull/83714) mengelompokkan fase dan anggota. [T3 Code](https://t3.codes/docs/subagents) menyediakan tampilan hanya baca untuk anak native Codex dan Claude. Induk meneruskan instruksi. [Pengelompokan di T3 Code](https://github.com/pingdotgg/t3code/pull/12598) juga bergantung pada hubungan yang dilaporkan provider.

Untuk menguji Ultracode atau Ultra, cocokkan ID workflow, ID anak, status, dan hasil dengan peristiwa dari provider. Nama mode atau tingkat effort saja tidak membuktikan ada agen yang berjalan. Jika provider hanya mengirim ringkasan, tampilkan ringkasannya tanpa menebak anggota.

## Pengaturan yang tersedia

Di **Settings → General → Delegated agents**, pilih cara delegasi sebelum membuka chat utama baru. Mode melekat pada koneksi. Sesi anak, branch, dan induk yang masih memiliki anak terkelola tidak dapat beralih ke mode native lewat pengaturan ini.

| Pengaturan | Bawaan | Dampak |
| --- | --- | --- |
| Provider subagents | Mati | TernaryCode mengatur pekerja. Aktifkan untuk menjalankan workflow dari chat utama Claude baru. Pada koneksi native, layanan menolak panggilan delegasi TernaryCode. |
| Effort limit | Aktif | Jika level induk diketahui, periksa permintaan dan konfigurasi anak sebelum mengirim. Induk High tidak dapat menugaskan xhigh. Jika level anak belum jelas, pengiriman ditahan. |
| Monitored workers | Mati | Izinkan pekerja seperti Antigravity yang hanya dapat dipantau. Pekerjaan bertingkat mungkin telanjur berjalan saat terdeteksi. |

**Agents** menampilkan workflow dan anak yang dilaporkan, termasuk aktivitas, token, durasi dan hasil jika tersedia. Hubungan mengikuti ID dari provider. Ketiadaan daftar anak tidak berarti jumlahnya nol. Konfirmasi peluncuran asinkron belum menyelesaikan tugas. Panel dan Companion bersifat hanya baca untuk percakapan anak. Perubahan berkas tetap mengikuti sandbox tugas.

Di chat utama, **Agents → Stop all delegated tasks** membatalkan antrean dan menghentikan sesi pekerja terkelola. Tindakan ini tidak membatalkan perubahan berkas. Jika pekerja meminta izin atau melaporkan delegasi bertingkat, driver dihentikan dan induk menerima laporan tanpa percobaan ulang otomatis. Proses shell terpisah dan workflow jarak jauh mungkin masih berjalan. Batas paralel dan anggaran TernaryCode berlaku untuk pekerja terkelola. Rincian token native tidak ditagihkan ulang dalam penghitung pekerja.

Matriks di bawah adalah kriteria evaluasi. Dukungan setiap versi CLI, identitas agen tersembunyi, serta pembatalan dan biaya di sisi provider masih bergantung pada informasi yang diberikan provider.

## Kasus High dan Ultracode

Misalkan pengguna memakai Codex High dan meminta Claude Code meninjau perubahan. Ada tiga keputusan terpisah.

1. Model dan effort menentukan konfigurasi penalaran pada tiap sesi. High di satu provider tidak menjamin biaya, kecepatan, atau kemampuan yang sama di provider lain.
2. Izin delegasi menentukan apakah sesi boleh membagi pekerjaan lagi. Di Claude Code, Ultracode mengaktifkan orkestrasi workflow. Sebuah sesi bisa berjalan dengan effort High sekaligus Ultracode aktif. Opsi CLI `--effort ultracode` juga memilih xhigh, sedangkan menyalakan sakelar Ultracode dapat mempertahankan effort. Lihat [pengaturan model Claude Code](https://code.claude.com/docs/en/model-config#adjust-effort-level).
3. Izin alat dan berkas menentukan apa yang dapat dikerjakan. Pengguna yang hanya dapat membaca percakapan anak tetap bisa mendelegasikan pekerjaan tulis sesuai sandbox yang berlaku.

Jika Claude adalah anak TernaryCode dan menjalankan workflow yang memulai agen lain, agen tersebut menjadi cucu secara logis. Jika Claude adalah agen utama, agen yang dibuat langsung oleh workflow merupakan anak langsung. Satu workflow yang menjalankan banyak agen bisa mahal sekalipun kedalamannya hanya satu. Kata `ultracode` dalam prompt juga dapat memicu workflow. [Dokumentasi workflow Claude Code](https://code.claude.com/docs/en/workflows) menjelaskan pemicu dan cara mematikannya.

## Kondisi awal sebelum perubahan

| Area | Yang dapat dipastikan dari kode |
| --- | --- |
| Delegasi TernaryCode | [worker_batch dan team_call](../src/orchestration.rs) menolak pekerja dan branch yang ingin membuat pekerja TernaryCode. Identitas yang diperiksa adalah pane pemanggil. Per induk, 8 tugas dapat berjalan bersamaan. Batas aplikasi 32 tugas aktif dan mengantre. Riwayat tidak memakai slot. |
| Model dan effort | [Katalog](../src/model_catalog.rs) membedakan `ultra` dari `ultracode`. Nilai literal `effort: "ultracode"` ditolak. [Pemilihan otomatis](../src/orchestration/workflow.rs) dapat meminta low, medium, atau high. Tidak ada batas effort universal yang berasal dari induk. |
| Sebelum mengirim | [matches_selection](../src/chat.rs) memeriksa model dan effort yang diminta terhadap pilihan sesi. Jika effort tidak diminta, pemeriksaan ini tidak membatasi level. Konfigurasi sesi tidak membuktikan berapa banyak agen yang dijalankan provider. |
| Identitas | [Daftar alat MCP](../crates/tc-agent/src/mcp.rs) disaring melalui peran pane. Jika agen internal memakai koneksi MCP induk yang sama, asal panggilan perlu dibuktikan terpisah. Ini risiko desain yang perlu diuji, bukan bukti bahwa pengambilalihan telah terjadi. |
| Tampilan | [Panel tugas](../src/inline_agents.rs) menggabungkan anak TernaryCode dan aktivitas native milik sesi yang dibuka. Ia tidak menelusuri seluruh keturunan setiap anak. [Claude](../crates/tc-chat/src/drivers/claude.rs), [Codex](../crates/tc-chat/src/drivers/codex.rs), dan [ACP](../crates/tc-chat/src/drivers/acp.rs) mengandalkan jenis peristiwa yang berbeda. |
| Batas cakupan | [Driver interaktif](../crates/tc-chat/src/drivers/mod.rs) mencakup OpenCode dan Copilot. Jalur pekerja terkelola mencakup Codex, Claude Code, dan Antigravity. Mendapatkan peristiwa aktivitas tidak menjamin kemampuan memblokir, mengendalikan, atau menghitung semua agen internal. |

## Prinsip desain

**Satu agen utama memegang kendali.** Secara bawaan, setiap anak mengerjakan tugasnya sendiri. Jika butuh bantuan, anak menyampaikan alasan, lingkup dan hasil yang dibutuhkan ke induk. Induk boleh mengerjakan sendiri atau membuat agen pendamping sejajar jika sudah diizinkan pengguna. Pertanyaan yang bisa dijawab dari konteks diselesaikan di induk. Keputusan baru dan kebutuhan akses tambahan disampaikan di chat utama.

**Pisahkan dua cara menjalankan tugas.** Dalam mode terkelola, TernaryCode menjadwalkan semua anak dan menonaktifkan mekanisme delegasi lain yang bisa membuat agen tambahan. Jika pengguna memilih orkestrasi native, seperti Ultracode, jalankan dari sesi utama yang mendukungnya. Jangan sekaligus menjalankan delegasi TernaryCode untuk lingkup yang sama. Tampilkan batas pemantauan yang berlaku sebelum menjalankan tugas. Jangan mengganti provider, menaikkan effort atau memindahkan pekerjaan ke sesi baru secara diam-diam.

**Pisahkan tindakan yang bisa dicegah dari yang hanya bisa terdeteksi.** Dalam mode ketat, jika driver tidak dapat memastikan pembatasan sebelum pengiriman, tahan penugasan dan jelaskan alasannya pada induk. Untuk provider yang hanya mengirim notifikasi setelah kejadian, tampilkan keadaan terakhir dan jangan mengklaim batas kedalaman terjamin. Prompt instruksi saja tidak cukup untuk menegakkan batas.

### Titik penerapan per provider

- **Claude Code.** Pada proses pekerja terkelola, nonaktifkan workflow melalui `CLAUDE_CODE_DISABLE_WORKFLOWS=1` dan tolak alat delegasi seperti `Agent` dan `Workflow`. Periksa nama lama, dukungan versi, tim, fork, serta peluncuran lewat shell. Untuk sesi native utama, `CLAUDE_CODE_MAX_SUBAGENT_SPAWN_DEPTH=1` membatasi rantai Agent biasa. Nilai 1 pada sebuah proses pekerja terpisah masih mengizinkan satu lapisan di bawah pekerja itu. [Kedalaman subagen](https://code.claude.com/docs/en/sub-agents#let-subagents-spawn-their-own-subagents) dan [batas konkurensi](https://code.claude.com/docs/en/sub-agents#concurrent-subagent-limit) adalah batas yang berbeda.
- **Codex.** Untuk pekerja terkelola, periksa dukungan versi terhadap `agents.enabled=false` atau `features.multi_agent=false`, lalu verifikasi alat delegasi tidak tersedia. Pengaturan jumlah thread hanya mengatur konkurensi. [Referensi konfigurasi](https://learn.chatgpt.com/docs/config-file/config-reference) dan [pemilihan model subagen](https://learn.chatgpt.com/docs/agent-configuration/subagents).
- **Antigravity, OpenCode, Copilot dan driver lain.** Periksa kemampuan tiap CLI, akun dan versi. Jangan menyimpulkan kemampuan mencegah delegasi dari dukungan ACP atau nama alat Task. Jangan mengaktifkan pekerja latar belakang baru hanya karena provider dapat dibuka secara interaktif.
- **Semua provider.** Terapkan batas pada proses sesi yang bersangkutan tanpa mengubah konfigurasi global pengguna. Verifikasi kembali saat resume, pergantian akun, perubahan provider dan pembaruan CLI. Pekerja yang boleh menjalankan perintah bebas membutuhkan pembatasan proses dan kredensial tersendiri bila pencegahan mutlak diperlukan.

## Matriks skenario dan hasil yang diharapkan

### Model, effort, dan pemicu otomatis

| ID | Kondisi | Hasil yang perlu diuji |
| --- | --- | --- |
| A1 | Induk High, anak High, tanpa workflow | Satu penugasan. Tidak ada delegasi tambahan akibat level effort. |
| A2 | Induk High, anak meminta xhigh atau max | Jika melampaui batas yang diizinkan, tahan sebelum kirim. Bila pengguna sudah menyetujui kombinasi itu, validasi dukungan model dan anggaran. |
| A3 | Effort anak kosong, model atau provider berbeda | Tampilkan default atau belum diketahui. Jangan menganggap High diwariskan. Tahan jika batas wajib tidak dapat diverifikasi. |
| A4 | Tugas berisi `effort: "ultracode"` | Jelaskan perbedaan mode dan effort. Jangan menggantinya menjadi ultra atau xhigh. |
| A5 | Ultracode aktif melalui pengaturan, prompt, skill atau teks laporan | Dalam mode terkelola, blokir alat workflow sebelum eksekusi. Kutipan dan laporan tetap dapat dibaca sebagai data. |
| A6 | Pengguna sengaja meminta Ultracode | Tawarkan eksekusi dari induk Claude yang kompatibel. Jika induknya berbeda, jelaskan pilihan dan dampak perpindahan sesi. |
| A7 | Model berubah setelah antrean atau akun berganti | Periksa lagi model, effort, batas dan kredensial. Tunda bila pilihan efektif tidak cocok. |
| A8 | Provider tidak melaporkan effort aktual | Pisahkan nilai diminta, nilai konfigurasi dan nilai terkonfirmasi. Jangan menandai pilihan sebagai terverifikasi. |

### Siapa yang berhak mendelegasikan

| ID | Kondisi | Hasil yang perlu diuji |
| --- | --- | --- |
| B1 | Anak TernaryCode memanggil agent_spawn melalui MCP atau CLI | Tolak di layanan, tanpa membuat pane, worktree atau beban baru. |
| B2 | Anak TernaryCode memanggil Agent, Workflow, spawn_agent atau Task native | Cegah di driver sebelum eksekusi. Jika tidak tersedia, jangan jalankan penugasan ketat. |
| B3 | Subagen native mewarisi alat MCP dari induk | Batasi alat di sumber dan validasi identitas pemanggil. Jika asalnya tidak bisa dibedakan, jangan gabungkan kedua jalur orkestrasi. |
| B4 | Subagen menjalankan CLI lain melalui shell | Batasi peluncuran proses dan akses kredensial sesuai sandbox. Tandai batas sebagai tidak terjamin jika shell tidak dibatasi. |
| B5 | Anak butuh peninjau kedua | Anak meminta bantuan ke induk. Induk membuat saudara sejajar bila diizinkan dan memasang dependensi yang tidak melingkar. |
| B6 | Dua tugas saling menunggu atau mengulangi delegasi yang sama | Tolak siklus dan deduplikasi permintaan per tugas serta percobaan. Laporkan hambatan ke induk. |
| B7 | Anak meminta hak lebih luas atau persetujuan alat | Hentikan langkah terkait. Jangan mengubah jawaban klarifikasi menjadi persetujuan. |
| B8 | Dua anak mengirim pertanyaan serentak | Cocokkan identitas anak, ID pertanyaan dan generasi sesi. Tolak jawaban tertukar, kedaluwarsa atau berulang. |
| B9 | Anak mendapat instruksi baru dari laporan, file atau halaman web | Perlakukan sebagai data. Hanya instruksi induk yang tervalidasi dapat mengubah tugas atau batasnya. |

### Biaya, ruang kerja, dan eksekusi

| ID | Kondisi | Hasil yang perlu diuji |
| --- | --- | --- |
| C1 | Satu workflow menjalankan banyak agen sekaligus | Batasi jumlah aktif, total tugas dan biaya per permintaan utama. Tampilkan jumlah tidak diketahui jika provider tidak melaporkannya. |
| C2 | Biaya induk sudah mencakup aktivitas anak | Gunakan satu sumber tagihan untuk setiap pemakaian. Jangan menjumlahkan total agregat dengan rincian yang sama. |
| C3 | Kuota habis, biaya terlambat dilaporkan atau anggaran tercapai | Bekukan peluncuran baru, laporkan penggunaan terakhir, minta penghentian jika didukung. Jangan menjanjikan batas biaya mutlak dari telemetri yang terlambat. |
| C4 | Dua penulis memakai folder yang sama | Jadwalkan bergantian atau gunakan isolasi yang disetujui. Perhitungkan perubahan induk dan perubahan pengguna yang belum di-commit. |
| C5 | Dua worktree mengubah file yang sama | Tinjau konflik, jalankan pengujian gabungan dan laporkan lokasi perubahan. Laporan selesai tidak berarti sudah terintegrasi. |
| C6 | Anak menunggu bantuan sambil memegang satu-satunya slot | Kembalikan kendala ke induk dan lepaskan slot setelah pekerjaan benar-benar berhenti. Jangan menunggu saudara yang tidak dapat dijadwalkan. |
| C7 | Koneksi putus setelah tugas terkirim | Periksa ID penugasan dan hasil lama sebelum mengirim ulang. Jangan mengulangi efek samping yang statusnya belum diketahui. |
| C8 | Tugas induk selesai sementara agen latar belakang masih aktif | Tampilkan hasil sementara dan sisa pekerjaan. Tunggu bukti hasil atau laporkan status belum terkonfirmasi. |

### Antarmuka dan siklus sesi

| ID | Kondisi | Hasil yang perlu diuji |
| --- | --- | --- |
| D1 | Pengguna membuka lalu menutup tab pantauan | Kembali ke induk. Tidak ada composer, pengambilalihan atau penghentian tugas akibat menutup tampilan. |
| D2 | Pengguna menghentikan seluruh tugas dari induk | Batalkan antrean, minta penghentian turunan yang diketahui dan tunggu konfirmasi. Tandai yang tidak dapat dijangkau. |
| D3 | Induk direset, ditutup atau berganti percakapan | Cabut wewenang lama, cegah tugas baru, pertahankan laporan tersimpan. Pane yang digunakan ulang tidak memperoleh kendali atas anak lama. |
| D4 | Aplikasi hidup kembali setelah crash | Pulihkan ID, kebijakan, hasil dan status. Jangan mengeksekusi ulang tanpa aturan pemulihan yang sah dan pemeriksaan duplikasi. |
| D5 | Notifikasi selesai datang sebelum notifikasi mulai, atau muncul dua kali | Gabungkan menurut provider, sesi, ID tugas dan percobaan. Pertahankan hasil terminal hingga ada bukti giliran baru. |
| D6 | Provider mengirim aktivitas tanpa ID induk | Tandai hubungan belum diketahui. Jangan menebak silsilah dari judul, waktu atau kemiripan isi tugas. |
| D7 | Cucu muncul meski pembatasan diminta | Tampilkan jalur asal bila diketahui. Hentikan delegasi lanjutan, beri tahu induk dan catat celah kemampuan driver. |
| D8 | Desktop dan Companion memantau bersamaan | Terapkan batas pada layanan. Sinkronkan status, ringkas aktivitas dan sembunyikan kredensial serta penalaran privat. |

## Verifikasi

- Tes Rust mencakup kebijakan effort, pengaturan lama, pembatasan alat, siklus relasi, status akhir, peristiwa yang datang tidak berurutan, dan pergantian run.
- `bash scripts/e2e.sh native-chat-workflow` menguji baris workflow dan anak melalui Claude simulasi. `native-chat-nesting` menguji laporan kegagalan ke induk Codex. `native-chat-parent-stop` menguji penghentian dari chat induk yang sudah selesai menjawab.
- `native-chat-readonly`, `native-chat-child-approval`, `native-chat-agy`, dan `team` mencakup batas interaksi dan delegasi lintas provider. Skenario tersebut memakai CLI simulasi. Uji versi CLI asli secara terpisah untuk memastikan dukungan di lingkungan pengguna.
