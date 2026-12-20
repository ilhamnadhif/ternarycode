# Audit siklus sesi TernaryCode

20 Desember 2026 · Basis `089ffc7` beserta perubahan lokal pada saat audit · Rekomendasi produk dan rencana uji

## Keputusan dalam satu menit

**Untuk tab agen, × menutup tampilan. Stop menghentikan pekerjaan.** Sesi yang masih bekerja atau menunggu keputusan tetap terlihat di sidebar. Klik sekali untuk kembali ke tempat yang sama. Keluar dari aplikasi punya konsekuensi tersendiri.

**Saat ini × masih bisa memutus pekerjaan.** Selama perbaikan belum diterapkan, pindah tab atau lipat grup di sidebar. Jika perlu menyembunyikan seluruh aplikasi, gunakan tombol tutup jendela. Hindari Quit atau restart ketika masih ada tugas penting.

| Yang ingin dilakukan | Interaksi yang disarankan | Janji kepada pengguna |
|---|---|---|
| Merapikan tab | ×, klik tengah, atau ⌘W pada tampilan agen | Pekerjaan, draft, relasi, dan permintaan persetujuan tetap ada. |
| Kembali ke pekerjaan | Klik sidebar, Sessions, atau notifikasi | Fokus tampilan yang ada. Jika tersembunyi, tampilkan sekali. |
| Menghentikan pekerjaan | Stop pada sesi yang dituju | Hanya target itu. Tetap tampil sampai status bisa dipastikan. |
| Meninjau hasil | Buka sesi induk → Session tree | Setiap tugas punya hasil, kendala, atau keterangan bahwa hasil belum diketahui. |
| Mengakhiri terminal atau worker | End session dengan penjelasan dampak | Proses yang dituju berakhir. Riwayat lokal mengikuti kebijakan simpan. |
| Merapikan riwayat | Archive setelah selesai dan tersimpan | Bisa ditemukan lagi. Penghapusan permanen adalah tindakan terpisah. |

Tiga tindakan pertama cukup untuk penggunaan sehari-hari. Taruh tindakan lanjutan di menu konteks. Hindari dialog untuk sekadar berpindah tampilan. Untuk terminal biasa, pertahankan arti tutup terminal yang dikenal pengguna dan beri peringatan jika ada proses, input berharga, atau child yang bergantung padanya.

## Temuan yang menentukan desain

| Prioritas | Yang terjadi pada kode saat audit | Dampak dan keputusan |
|---|---|---|
| P0 | × dan klik tengah mengirim `CloseTab`. Pemeriksaan `Pane::busy_with` bergantung pada PTY. Chat native bisa berjalan tanpa PTY. Saat pane dilepas, aplikasi membuang hubungan sesi, mematikan driver chat, dan menutup PTY jika ada. | Main, Branch, atau approval bisa hilang tanpa dialog. Lindungi seluruh jalur tutup terlebih dahulu. Jangan mengklaim tugas di sisi provider pasti berhenti. |
| P0 | ⌘W memperhitungkan fokus. `terminals_take_keys` mengecualikan chat yang sedang aktif. Menu pane, tombol ×, aplikasi pendamping, dan tool memiliki jalur berbeda. | Hasil tindakan serupa bisa berbeda. Satukan pemeriksaan dampak setelah menentukan target. Tetap hormati fokus file, browser, pencarian, dan dialog. |
| P0 | Menutup induk membatalkan pertanyaan child dan menghapus otoritas induk. Terminal child yang berada di luar target tutup tetap terbuka. Branch kehilangan rujukan sumber. | Child dapat terus mengubah file tanpa bisa melapor ke induk lama. Sembunyikan induk tanpa melepas hubungan. Akhiri induk hanya dengan penyelesaian dependensi yang eksplisit. |
| P0 | Quit memeriksa chat sibuk. Jalur update di tempat dapat melewati pemeriksaan itu lalu menghentikan semua chat. Remove Project dan dialog worktree mengandalkan pemeriksaan PTY untuk proses sibuk. | Lindungi quit, update, penghapusan proyek dan worktree dengan pemeriksaan yang sama. Menyimpan transkrip tidak menjamin eksekusi bisa dilanjutkan. |
| P0 | Saat menghapus worktree, entri proyek dilepas sebelum Git berhasil. Pemanggilan Git menggunakan mode paksa. Dialog sudah menampilkan sejumlah risiko, tetapi keadaan folder bisa berubah selama dialog terbuka. | Periksa ulang file, editor, tugas dan target Git. Jika gagal, pertahankan entri dan tampilkan cara memulihkan. Pisahkan penghapusan cabang Git. |
| P1 | `Project::panes()` dibentuk dari tab. Sidebar, simpan, restore, fokus, pemeriksaan saat quit, dan pencarian child memakai daftar tersebut. | Menghapus tab saja akan membuat sesi hidup sulit ditemukan atau luput dari penyimpanan. Buat daftar sesi independen sebelum mengubah arti ×. |
| P1 | Draft teks, judul, sebagian pengaturan, ID dan konteks branch disimpan untuk pane yang ada. Antrean, lampiran draf, pertanyaan, izin, laporan, dan progres subagent tidak seluruhnya masuk data pemulihan. | Draft dapat hilang saat pane dibuang. Setelah restart, tampilkan hal yang benar-benar bisa dipulihkan. Jangan mengirim ulang otomatis. |
| P1 | Stop chat mengirim interrupt. Setelah turn selesai tanpa error, jalur normal bisa mengambil prompt berikutnya. | Saat pengguna memilih Stop, tahan antrean sampai dipilih Lanjutkan. Uji kondisi balapan ketika jawaban selesai bersamaan dengan Stop. |
| P1 | Batas worker terbuka adalah **8 per induk, 32 total**, termasuk worker selesai yang masih terbuka. Child tidak dapat membuat worker bertingkat. | Sembunyikan tab tanpa membebaskan slot palsu. Sediakan cara menyimpan hasil lalu mengakhiri worker selesai. Hindari auto-close worker aktif. |

P0 berarti perlu ditangani sebelum mengubah perilaku tutup secara luas. P1 berarti perlu ditangani sebelum menjanjikan kesinambungan sesi di background.

## Batas kendali per jenis

| Jenis | Siapa yang mengendalikan | Arti selesai | Hubungan dengan file |
|---|---|---|---|
| Main | Pengguna | Turn berakhir. Tugas turunan dinilai secara terpisah. | Mengikuti folder sesi. |
| Subagent provider | Provider melalui sesi pemilik | Hanya status akhir yang dilaporkan untuk ID tersebut. Tugas selesai, gagal, dan belum diketahui harus dibedakan. | Mengikuti kemampuan provider. Jangan menjanjikan isolasi. |
| Child Session | Induk langsung atau pengguna yang mengambil alih | Laporan final untuk penugasan yang tepat. Verifikasi keluaran sebelum menyimpulkan pekerjaan beres. | Terminal di folder proyek induk. Perubahan file bisa langsung terlihat oleh sesi lain. |
| Branch Session | Pengguna di percakapan baru | Independen dari sumber. Branch dapat menjadi induk delegasi sendiri. | Berbagi folder dan menerima cuplikan konteks sekali. Percakapan dan perubahan file tidak digabung otomatis. |
| Worktree | Pengguna melalui Git dan proyek | Tidak punya status pekerjaan sendiri. Tampilkan ringkasan sesi di dalamnya. | Direktori kerja Git lain. Layanan, port, basis data, akun, dan sebagian metadata Git masih bisa dipakai bersama. |

Sesi induk perlu bisa mengelola **delegasi langsung**. Untuk branch cukup sediakan navigasi dan asal percakapan. Untuk worktree tampilkan lokasi dan buka proyek terkait. Tidak ada hak implisit bagi induk untuk menghentikan semua pekerjaan di folder yang sama.

## Matriks keputusan dan kriteria penerimaan

Semua baris berikut adalah **perilaku yang diusulkan untuk diuji**. Hasil pengamatan build sekarang ada di bagian verifikasi. Gunakan ID kasus untuk melacak implementasi dan tes.

### A. Tab, pane, dan navigasi

| ID | Situasi | Hasil yang diharapkan |
|---|---|---|
| A01 | × pada Main atau Branch yang bekerja | Tab hilang. Proses, transkrip, antrean, dan relasi tetap aktif di sidebar. Tidak ada permintaan cancel. |
| A02 | × pada Child yang bekerja | Terminal tetap berjalan dan tetap milik induk. Induk bisa membaca hasil atau menerima pertanyaan tanpa membuka tab child. |
| A03 | × saat menyambung atau menunggu giliran | Pertahankan satu upaya yang sudah dimulai. Tampilkan Connecting atau Queued. Buka kembali tanpa mengirim dua kali. |
| A04 | × saat idle tanpa draft | Sesi bernama tetap bisa dibuka dari Sessions. Boleh melepas runtime yang aman dipulihkan setelah tersimpan dan tanpa dependensi. |
| A05 | Chat baru benar-benar kosong | Boleh dibuang jika tidak ada draft, lampiran, konteks branch, sesi provider, pekerjaan, atau hubungan. |
| A06 | Draft, pilihan file, atau pesan tertunda | Simpan di sesi yang sama. Jika penyimpanan gagal, pertahankan akses lokal dan tunjukkan risiko sebelum tindakan destruktif. |
| A07 | Klik tengah atau ⌘W | Gunakan aturan × sesuai target. ⌘W pada split menutup tampilan yang fokus. File, browser dan dialog mengikuti aturannya sendiri. |
| A08 | Satu tab berisi beberapa pane | × tab menyembunyikan tampilan agen di seluruh tab. Jika ada terminal biasa yang akan berakhir, jelaskan dampak secara kolektif. Batal mempertahankan semua pane. |
| A09 | Tab terakhir | Tampilkan keadaan kosong dengan akses ke Sessions dan Run Agent. Hindari meluncurkan shell atau agen baru hanya karena semua tampilan disembunyikan. |
| A10 | Pindah proyek, lipat grup, sembunyikan sidebar atau jendela | Tidak memicu stop. Jumlah tugas aktif dan menunggu muncul pada induk terlipat. |
| A11 | Klik sesi yang sudah terbuka, termasuk split atau zoom | Fokus proyek, tab dan pane yang benar, tampilkan cabang sidebar yang tersembunyi. Pertahankan draft dan posisi baca. |
| A12 | Buka sesi tersembunyi dari sidebar dan notifikasi bersamaan | Gunakan satu sesi dan satu tampilan aktif. Jangan membuat driver atau PTY kedua. |
| A13 | Tutup tab nonaktif, pindahkan urutan, atau klik × dua kali | Target memakai ID stabil. Fokus tetap pada pekerjaan saat ini. Klik lama tidak boleh mengenai tab pengganti. |
| A14 | Close others atau Close all | Hitung target sekali. Pisahkan tampilan yang dapat disembunyikan dan proses yang akan dihentikan. Jangan melewati perlindungan per sesi. |

### B. Tugas, hasil, dan hak kendali

| ID | Situasi | Hasil yang diharapkan |
|---|---|---|
| B01 | Parent menunggu child dan tab parent disembunyikan | Pertahankan hubungan dan antrean peristiwa. Parent tetap dapat menerima laporan. |
| B02 | Child mengajukan pertanyaan biasa | Tandai Needs input pada child, induk, dan proyek. Notifikasi membuka pertanyaan yang tepat. Jawaban hanya sekali untuk ID pertanyaan yang masih aktif. |
| B03 | Izin menjalankan perintah, akses file, atau login diperlukan | Tampilkan permintaan asli pada pemiliknya. Jangan otomatis menyetujui, menolak, atau mengubahnya menjadi pesan biasa. |
| B04 | Pertanyaan kedaluwarsa, dijawab dari perangkat lain, atau sesi berganti | Tutup permintaan lama dengan alasan. Tolak respons terlambat. Jangan mengirimnya sebagai prompt baru. |
| B05 | Child sedang dikendalikan induk | Pengguna boleh melihat terminal. Input langsung perlu Take control. Induk memakai Send task atau Answer question hanya bila valid. |
| B06 | Take control saat pengiriman, pertanyaan, atau persetujuan berlangsung | Selesaikan transaksi lebih dahulu atau batalkan secara eksplisit. Jangan beri dua pihak akses mengetik bersamaan. |
| B07 | Pengguna memegang kendali lalu menyembunyikan child | Kendali tetap pada pengguna. Parent boleh memantau dan memfokuskan. Kirim, jawab, dan akhiri dari parent tetap terkunci. |
| B08 | Return control dengan teks terminal belum terkirim | Minta pengguna menyelesaikan atau membersihkan input. Jangan mengirim Enter ke draft pengguna. |
| B09 | Child melapor selesai saat tersembunyi | Simpan laporan per penugasan sebelum menandai selesai. Beri satu tanda belum dibaca. Jangan memindahkan fokus otomatis. |
| B10 | CLI idle, keluar dengan kode nol, atau tidak memberikan laporan | Bedakan Ready, Exited dan No report. Tampilkan hasil belum terverifikasi. Parent bisa meninjau atau meminta laporan. |
| B11 | Child gagal, kena limit, atau melaporkan model berbeda | Tampilkan penyebab di detail dan pilihan tindakan yang sesuai. Jangan menganggapnya sukses atau mengulang efek samping secara diam-diam. |
| B12 | Parent selesai tetapi child masih berjalan | Ringkas sebagai “Jawaban selesai · 2 tugas berjalan”. Jangan menandai seluruh pekerjaan selesai. |
| B13 | Subagent provider melapor status berulang, sebagian, gagal, atau hilang | Gabungkan per ID. Pisahkan jumlah selesai, gagal, aktif, dan tidak diketahui. Jangan menghitung pemanggilan spawn sebagai keberhasilan. |
| B14 | Pengguna ingin melihat atau menghentikan subagent provider | Buka detail di sesi pemilik. Tawarkan aksi individual hanya jika kemampuan itu terkonfirmasi. Jika hanya ada Stop turn, jelaskan cakupannya. |
| B15 | Branch membuat child sendiri atau branch lanjutan | Hak kendali mengikuti induk delegasi langsung. Sumber branch hanya mendapat navigasi ke turunan yang diizinkan. |
| B16 | Child mencoba membuat child lain atau mengelola sibling | Pertahankan larangan delegasi bertingkat pada worker dan pemeriksaan kepemilikan. Arahkan kembali ke induk. |
| B17 | Batas delapan per induk atau 32 global tercapai | Jelaskan slot yang terpakai. Tawarkan tinjau dan akhiri worker selesai setelah laporan tersimpan. Sembunyikan tab tidak mengubah kuota worker. |
| B18 | Penugasan susulan pada child yang sama | Buat nomor penugasan baru. Hasil lama tetap dapat ditinjau. Laporan lama tidak menutup tugas baru. |

### C. Stop, reset, dan pengakhiran

| ID | Situasi | Hasil yang diharapkan |
|---|---|---|
| C01 | Stop turn di Main atau Branch | Kirim satu interrupt untuk turn aktif. Tahan antrean. Biarkan child TernaryCode, branch lain, dan file tetap utuh. |
| C02 | Stop pada worker PTY | Pakai interupsi yang didukung CLI dan diverifikasi. Jika hanya bisa mengakhiri terminal, gunakan label End session dengan konfirmasi. Jangan menebak tombol terminal. |
| C03 | Stop bersamaan dengan hasil final | Hasil final yang sudah terverifikasi tetap tercatat. Batalkan interrupt terlambat bila target berganti. |
| C04 | Tidak ada konfirmasi interupsi atau koneksi putus | Tampilkan Stopping lalu status belum diketahui. Periksa ulang sebelum mencoba lagi. Force end hanya sesudah konfirmasi dampak. |
| C05 | Akhiri child yang bekerja atau menunggu | Jelaskan tugas dan pertanyaan yang akan terputus. Setelah dikonfirmasi, beri tahu induk, simpan hasil parsial, dan bedakan dihentikan dari gagal. |
| C06 | Akhiri child yang selesai | Simpan hasil, tandai akhir sesi, bebaskan slot setelah proses benar-benar selesai. Akses laporan tetap ada di induk. |
| C07 | Akhiri induk dengan child aktif | Default aman adalah kembali atau sembunyikan. Pilihan eksplisit untuk melepaskan child menjadi terminal mandiri atau mengakhiri child terpilih. Jelaskan hilangnya saluran laporan dan pertanyaan. |
| C08 | Akhiri sumber branch | Branch tetap mandiri beserta child miliknya. Pertahankan keterangan sumber berakhir tanpa memberi akses ke sesi baru yang kebetulan memakai pane sama. |
| C09 | /new atau Run Agent | Buat percakapan baru. Draft, child, konteks dan tugas sesi sebelumnya tidak berpindah. |
| C10 | /clear atau ganti percakapan di pane yang sama | Cegah saat sibuk. Jika ada dependensi atau draft, tawarkan percakapan baru dahulu. Reset yang dikonfirmasi membatalkan otoritas, queue, dan permintaan lama secara eksplisit. |
| C11 | Pengguna ingin menghentikan satu kelompok | Tampilkan daftar target dan status sebelum konfirmasi. Branch independen dan worktree lain di luar cakupan default. Laporkan keberhasilan atau kegagalan tiap target. |
| C12 | Arsip, hapus lokal, atau hapus data provider | Bedakan ketiganya. Arsip dapat dibuka kembali. Hapus memerlukan lingkup dan konfirmasi. Jangan menjanjikan penghapusan jarak jauh tanpa dukungan provider. |

### D. Pemulihan, akun, dan koneksi

| ID | Situasi | Hasil yang diharapkan |
|---|---|---|
| D01 | Aplikasi kembali dari minimize atau sleep | Cek ulang koneksi, waktu, dan status. Jangan jadikan data terakhir sebagai bukti proses masih hidup. |
| D02 | Quit saat ada pekerjaan, approval, child, atau draft berisiko | Tampilkan jumlah yang terpengaruh lintas proyek dan pilihan Batal, Sembunyikan jendela, atau Keluar dan hentikan. Simpan sebelum memutus. |
| D03 | Restart untuk update | Tunda bila ada runtime yang tidak dapat dipindah. Jika pengguna melanjutkan, tampilkan dampak terpisah untuk chat, terminal, layanan dan automasi. |
| D04 | Crash, mati listrik, atau proses driver hilang | Pulihkan snapshot terakhir. Tandai tugas Interrupted atau Unknown sampai ada bukti. Cek efek samping sebelum Retry. |
| D05 | Restart biasa dengan sesi tersimpan | Pulihkan judul, ID, relasi, akun, lokasi, keadaan lipatan, tampilan, dan draft. Cek ketersediaan CLI dan akun sebelum melanjutkan. |
| D06 | Child dipulihkan hanya dari metadata | Tampilkan Restored. Verifikasi pemilik, proses dan izin sebelum mengirim. Jangan menganggap kontrol manual, laporan atau pertanyaan lama masih valid. |
| D07 | Sesi lama tanpa ID, riwayat hilang, rusak, atau provider tidak dapat resume | Pertahankan metadata dan draft lokal. Tawarkan sesi baru dengan konteks yang dapat ditinjau. Jangan memilih obrolan terbaru lain secara otomatis. |
| D08 | Ganti akun atau provider di tengah pekerjaan | Cegah perpindahan manual yang memutus turn tanpa penjelasan. Pertahankan input, judul, relasi, dan profil child independen. |
| D09 | Limit dan failover otomatis | Hanya satu percobaan aktif. Cocokkan identitas akun dan sesi tujuan. Jika status pengiriman ambigu, tahan pengiriman ulang sampai diperiksa. |
| D10 | Login kedaluwarsa atau akun dihapus | Tandai Needs sign-in. Pertahankan sesi lokal. Hindari membuka riwayat lewat akun lain tanpa tindakan pengguna. |
| D11 | ID yang sama muncul pada dua akun atau folder | Kenali salinan yang benar-benar sama lewat asal terverifikasi. Jika meragukan, tampilkan akun dan direktori untuk dipilih. Jangan menyatukan berdasarkan judul. |
| D12 | Nama sesi berubah dari provider, rename manual, atau branch baru | Rename pengguna menang. Judul otomatis melekat pada sesi. Branch baru memakai prompt pertamanya sendiri. Hindari menyimpan prompt rahasia dalam judul. |
| D13 | Lampiran tidak tersedia, antrean belum terkirim atau approval kedaluwarsa setelah restart | Tampilkan item perlu ditinjau. Minta lampirkan ulang bila perlu. Jangan mengirim tanpa lampiran, memutar ulang persetujuan, atau menafsirkan draft sebagai tugas. |
| D14 | Driver lama mengirim respons terlambat setelah pergantian akun, /clear atau restart | Cocokkan sesi, generasi runtime dan ID tugas. Abaikan respons usang untuk state aktif. Jangan menutup sesi pengganti. |

### E. Proyek, worktree, dan perubahan file

| ID | Situasi | Hasil yang diharapkan |
|---|---|---|
| E01 | Main, Branch, dan Child menulis file yang sama | Tampilkan folder bersama. Untuk eksplorasi yang saling bertentangan, arahkan ke worktree terpisah sebelum mulai. Tinjau diff sebelum mengganti file. |
| E02 | Stop, tutup, atau gagal setelah menulis file | Pertahankan perubahan. Tawarkan Review changes. Jangan melakukan reset, revert, atau menghapus file otomatis. |
| E03 | Buka atau lipat worktree, pindah proyek, pindahkan tab | Folder dan sesi tetap ada. Pindah tampilan tidak memindahkan direktori kerja proses. |
| E04 | Melepas proyek dari daftar | Jelaskan bahwa folder tetap di disk. Daftar semua sesi, child, worktree, proses, editor, dan draft terdampak sebelum melepas. |
| E05 | Hapus worktree dengan sesi aktif | Tahan operasi sampai semua proses yang menyentuh folder ditangani, termasuk yang tersembunyi. Cek ulang setelah dialog konfirmasi. |
| E06 | Ada file berubah, untracked, ignored bernilai penting, editor belum disimpan, branch belum merge, atau Git belum selesai memeriksa | Tampilkan risiko dan pilihan tinjau/simpan. Jika pemeriksaan gagal, status tidak diketahui. Perlakukan penghapusan paksa dan cabang Git sebagai pilihan eksplisit terpisah. |
| E07 | Git gagal menghapus folder, branch gagal dihapus, atau folder sudah hilang | Laporkan hasil per langkah. Pertahankan metadata yang dibutuhkan untuk pemulihan. Remove from list pada lokasi hilang hanya melepas entri. |
| E08 | Merge saat agent masih menulis atau target berubah | Tunda hingga penulis berhenti. Validasi ulang HEAD, target dan file. Jangan otomatis hapus worktree setelah merge. |
| E09 | Worktree berbeda menjalankan layanan pada port yang sama | Deteksi konflik bila memungkinkan. Menutup sesi tidak boleh menghentikan layanan yang tidak dimiliki sesi itu. |
| E10 | Proyek dipindahkan, symlink berubah, atau folder dibuat kembali di path lama | Konfirmasi identitas repositori dan direktori sebelum resume, eksekusi perintah, merge atau penghapusan. |

### F. Antarmuka lain, beban, dan kegagalan parsial

| ID | Situasi | Hasil yang diharapkan |
|---|---|---|
| F01 | Mobile Companion, UI desktop atau perintah tool meminta penutupan | Bedakan sembunyikan tampilan dari akhiri proses pada API. Validasi server terhadap sesi, pemilik, dampak dan persetujuan. |
| F02 | Dua perangkat merespons permintaan yang sama | Terima satu jawaban sah. Perangkat lain menerima status sudah ditangani. Jangan memindahkan kontrol diam-diam. |
| F03 | Parent memakai `agent_close` | Pertahankan arti mengakhiri child dan persyaratan konfirmasi. Cek kepemilikan langsung, kontrol manual, generasi, pertanyaan dan aktivitas terbaru. |
| F04 | Pengguna menutup browser milik agen atau tab file | Hormati target dan perubahan editor. Beri tahu agen jika halaman yang dibutuhkan hilang. Jangan menutup sesi chat lain. |
| F05 | Sesi tersembunyi meminta perhatian saat pengguna bekerja di tempat lain | Tampilkan indikator pada proyek dan Inbox. Prioritaskan izin dan pertanyaan. Hindari suara atau notifikasi ganda dan perpindahan fokus paksa. |
| F06 | Banyak sesi tersembunyi menghabiskan memori, CPU, atau kuota | Pertahankan pemrosesan event tanpa menggambar seluruh transkrip. Hentikan retensi tampilan yang tidak perlu. Lepas hanya runtime idle yang aman dipulihkan. |
| F07 | Disk penuh, kegagalan simpan, atau metadata versi lama | Pertahankan salinan terakhir yang valid. Beri tahu pengguna sebelum melepaskan runtime. Sediakan jalur pemulihan tanpa mengirim prompt. |
| F08 | Otomasi terjadwal, terminal interaktif, atau layanan proyek | Ikuti pemilik dan siklus hidup masing-masing. Jangan menerapkan kebijakan tab chat ke semua proses atau menjanjikan pekerjaan bertahan setelah Quit. |
| F09 | Sesi dipulihkan dengan relasi rusak, siklus, atau parent berbeda proyek | Putus tautan yang tidak sah, pertahankan akses lokal ke sesi, dan jangan mewariskan otoritas lintas proyek. |
| F10 | Laporan memuat prompt privat, token, atau data sensitif | Redaksi sebelum notifikasi dan penyimpanan. Simpan ringkasan minimum dengan kontrol akses dan masa simpan yang jelas. Jangan memasukkan isi prompt ke log diagnostik. |

## Kontrak state dan layar yang disarankan

Jangan simpan satu status “open/closed” untuk mewakili tab dan eksekusi. Hitung dua dimensi terpisah. Relasi parent-child dan identitas branch merupakan data sesi.

| Runtime | Contoh | Label terlihat |
|---|---|---|
| Connecting | proses dimulai atau pemeriksaan akun | Menghubungkan |
| Queued | permintaan menunggu giliran | Antrean |
| Running | ada proses atau turn | Berjalan |
| Needs input | approval, pertanyaan atau kontrol pengguna | Perlu tindakan |
| Stopping | interrupt dikirim, hasil belum pasti | Menghentikan |
| Completed | provider memberi tanda selesai | Selesai, hasil tersedia |
| Failed | provider melaporkan kegagalan | Gagal |
| Interrupted | runtime berhenti sebelum hasil final | Terhenti |
| Unknown | koneksi hilang sebelum status final | Status tidak diketahui |

Di sampingnya, tampilkan **Opened** atau **Hidden** untuk tampilan. Arsip merupakan pengelompokan sejarah, bukan status proses. Mengarsipkan sesi hidup harus meminta penghentian terlebih dahulu.

Saat sebuah tab disembunyikan, simpan transkrip dan draft di bawah ID sesi yang sama. Drain event, proses report dan pencatatan selesai tetap berjalan. Saat pengguna membuka sesi, pasang kembali ke pane yang sama atau buat satu pane pemulihan yang memegang ID sesi itu. Pertahankan keunikan pane aktif per sesi, akun dan proyek. Proses yang tidak bisa di-resume dengan aman ditandai Interrupted saat pemulihan.

**Klik × sekali pada tab agent menyembunyikan tampilannya.** Klik tengah dan ⌘W melakukan hal yang sama setelah menentukan target sesuai fokus. Status pekerjaan tetap berada di Session tree dan ringkasan sidebar. Klik kanan menyediakan **End session…** dan **Archive**. Untuk terminal biasa, × menutup shell seperti perilaku terminal yang sudah dikenal pengguna, sesudah konfirmasi saat ada program atau draft. Perbedaan ini mencegah shortcut baru merusak kebiasaan terminal.

Menu parent merangkum child langsung, bukan menyamaratakan seluruh keturunan:

| Child | Status yang ditampilkan |
|---|---|
| Audit layout | Perlu tindakan · sesi yang sama |
| Perbaiki tes | Berjalan · sesi yang sama |
| Ringkas patch | Selesai · 4 file berubah |

Hitung status langsung dari worker, bukan jumlah permintaan spawn. Satu child bisa memiliki tugas lebih dari satu. Hitung child aktif, hasil menunggu review, dan pertanyaan. Hasil selesai tetap tersimpan sesudah pane child diakhiri. Parent yang turn-nya selesai tetap menampilkan child yang berjalan.

## Temuan berulang yang direproduksi

| Bukti | Hasil |
|---|---|
| Menutup tab Main saat turn berjalan pada fixture API Codex lokal | Tab sesi serta driver hilang tanpa dialog. Ini berpotensi menghentikan pekerjaan. |
| Menutup Branch saat turn berjalan | Branch hilang. Sumber masih terlihat. Branch independen ikut terpengaruh oleh penutupan tabnya sendiri. |
| Menutup saat approval tertunda | Tab tertutup tanpa dialog. Persetujuan tidak lagi dapat dijawab pada pane itu. |
| Menekan ⌘W ketika editor Chat native fokus | Tab tetap ada. Rute shortcut melompati close terminal. Perilakunya tidak sama dengan ×. |
| Menutup tab Main yang memiliki child | Child tetap jadi terminal dan branch tetap ada dengan link parent dilepas. Session tree mengonfirmasi child dan branch masih terdaftar. Laporan tidak dapat mencapai main yang sudah dihapus. |
| Menutup child yang bekerja lewat agent_close | Tool mewajibkan confirm_interrupt: true sesudah pemeriksaan status aktif. Ini pelindung pengelolaan child lewat tool, bukan lewat × GUI. |
| Restart Chat native setelah dua prompt dan title dari provider | Prompt pertama tetap tampil sama pada tab dan sidebar, termasuk sesudah restart. Prompt kedua dan rename provider fixture tidak mengubah judul. |
| Fold atau buka kembali project dan worktree | Sesi di child dan branch tetap terlihat, urutan tab tetap benar. |
| Batas delegasi dan berbagai kondisi child | 71 pemeriksaan team lulus pada fixture dengan CLIs tiruan. |

Fixture lokal tidak membuktikan perilaku setiap versi/provider eksternal, pembatalan turn di server, crash, atau koneksi jaringan. Treat hasil tersebut sebagai target uji manual sebelum rilis, bukan jaminan provider. Bukti tes tidak mengukur kehilangan update antara crash dan penyimpanan terakhir.

## Urutan implementasi supaya aman

1. **Satukan klasifikasi dampak tutup.** Satu fungsi menerima Pane ID stabil dan jalur tindakan, lalu membentuk rencana penutupan. Rekam PTY aktif, turn chat, status worker, parent dan child, pertanyaan, approval, antrean, lampiran, draft, file editor, serta proyek/worktree. Menu, ×, klik tengah, ⌘W, companion, quit, remove project, update, dan aksi tool memakai keputusan yang sesuai.
2. **Tutup lubang berhenti diam-diam.** Paling awal cek semua target Close tab dan Close pane, termasuk pane agent tanpa PTY, child, Main, Branch, approval, draft, pane bersplit, tab akhir, klik ganda dan tab nonaktif. Jangan menampilkan dialog “busy” secara keliru untuk sesi idle atau prompt hanya disusun.
3. **Rancang tutup vs stop dengan persisten state.** Persist session registry yang mencatat identitas akun, session ID, jenis, folder, branch parent, title, runtime terakhir, dan hidden/open. Uji migrasi berkas workspace lama, kegagalan tulis, pemulihan driver, duplikat sesi, dan instance aplikasi ganda. Sesudah itu, tutup tab chat menyembunyikan tampilan dan Stop mengirim interrupt.
4. **Pertahankan event tanpa pane terlihat.** Update indeks sesi saat provider melapor. Child memberikan event ke parent tetap. Queue dan approval mendapatkan ID dan masa berlaku. Simpan notifikasi per event dan jangan mengulang pesan yang terkirim.
5. **Buat End eksplisit.** Satu sesi atau satu child per aksi. Jelaskan efek samping, file yang tetap ada, dan status siblings. Minta persetujuan sebelum mengakhiri proses aktif. Tunggu state terminal provider atau tampilkan Unknown. Simpan laporan sebelum melepaskan runtime dan slot worker.
6. **Buat penutupan massal bertahap.** Buka daftar target, tampilkan sesi, proses, draft, file dan hubungan yang terputus. Ada Batal, Sembunyikan, dan Akhiri yang jelas. Uji timeout dan kegagalan pada satu target tanpa menyembunyikan kegagalan parsial.
7. **Lindungi proyek/worktree dan update.** Scan ulang sebelum operasi Git. Jangan paksa remove atau hapus entri hingga Git selesai. Uji proses agent, server, file editor, untracked, branch belum merge, kegagalan Git, dan kerja sama proses lain pada folder yang sama.
8. **Verifikasi semua rute.** Uji persetujuan, restart/crash simulasi, draft, disconnect, ganti akun, provider yang mengubah nama, subagent selesai/hilang, nested branch/child, akses folder dan akses kelola mobile. Pastikan tepat satu sesi dipulihkan dan tidak ada prompt replay.
9. **Baru aktifkan navigasi Sessions dan archive.** Uji pencarian akun/provider/path, sesi duplikat, judul sama, limit 8/32, Restore, Archive, dan delete lokal. Pastikan membuka sesi yang sudah aktif hanya fokus sekali.

**Syarat perilisan:** tidak ada aksi close yang mengirim interrupt atau memutus child tanpa nama tindakan yang menyatakan akibatnya; tidak ada sesi berjalan yang hilang dari daftar restore; hasil dan error parsial tetap dapat ditemukan; dan setiap event memiliki pemilik sesi dan identitas tugas. Perlakukan syarat ini sebagai gerbang implementasi, bukan alasan memblokir audit atau prototipe.

## Verifikasi pada build audit

| Cakupan | Hasil |
|---|---|
| Cargo tests workspace | 656 lulus. |
| Clippy workspace macOS dan Windows | Lulus dengan peringatan dijadikan error. |
| Native Chat keseluruhan | 167 pemeriksaan UI lulus. Mencakup judul, branch, import, resume, dan UI. |
| Worktree/sidebar agents | 22 pemeriksaan lulus. |
| Delegasi semua skenario | 71 pemeriksaan lulus, seluruh CLI menggunakan fixtures. |
| Audit reproduksi skenario tab | 24 pemeriksaan lulus. Main yang berjalan, draft, approval tertunda, branch sibuk dan parent dengan child plus branch. |
| Kebersihan patch | git diff --check lulus. |

## Perubahan guard penutupan

Guard penutupan pane kini mengklasifikasikan dampak sebelum menutup:

- proses foreground PTY,
- turn native chat yang sedang berjalan,
- draft atau lampiran yang belum dikirim,
- child session yang masih tercatat di bawah pane tersebut, termasuk statusnya.

Guard yang sama dipakai oleh tombol pane, aksi tutup pane, dan shortcut ⌘W. Penutupan tab melakukan pemeriksaan untuk seluruh pane dan memeriksa ulang sesaat sebelum penutupan. Jika ada dampak, dialog menampilkan sesi/proses terkait dan menjelaskan bahwa pekerjaan aktif dapat berhenti, draft dapat dibuang, dan child dapat kehilangan parent. Idle pane tanpa draft atau child ditutup tanpa dialog.

Dialog ini melindungi dari penutupan tak sengaja, tetapi pilihan **Close** tetap mengakhiri pane. Registry sesi persisten, aksi **Hide** yang mempertahankan runtime, event/approval di luar pane, resume setelah crash, dan penutupan massal bertahap masih menjadi pekerjaan lanjutan. Jadi ini belum memenuhi gerbang rilis penuh di atas: jangan menganggap pane tertutup sebagai sesi yang bisa dipulihkan. Jika proses provider sudah menerima prompt sebelum terputus, hasil akhirnya tetap bergantung pada provider.
