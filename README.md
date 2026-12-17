<div align="center">
  <img src="assets/icon/icon.png" alt="Biểu tượng ứng dụng tiktok-rs" width="112">
  <h1>tiktok-rs</h1>
  <p><strong>TikTok Web trong một ứng dụng desktop native, nhanh và nhẹ.</strong></p>
  <p>Viết bằng Rust với egui, OpenH264 và pipeline ISO-BMFF tự viết. Không WebView, không Electron, và không có trình phát trình duyệt bên dưới.</p>

  <p>
    <a href="https://github.com/nguyenphuquyet/tiktok-rs/releases/latest"><img src="https://img.shields.io/github/v/release/nguyenphuquyet/tiktok-rs?style=flat-square&color=fe2c55" alt="Bản phát hành mới nhất"></a>
    <a href="https://github.com/nguyenphuquyet/tiktok-rs/releases"><img src="https://img.shields.io/github/downloads/nguyenphuquyet/tiktok-rs/total?style=flat-square&color=fe2c55" alt="Lượt tải"></a>
    <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-333?style=flat-square" alt="Nền tảng">
    <img src="https://img.shields.io/badge/phase-7-fe2c55?style=flat-square" alt="Giai đoạn 7">
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-UNLICENSED-333?style=flat-square" alt="Giấy phép: UNLICENSED"></a>
  </p>

  <p>
    <a href="#tính-năng">Tính năng</a> ·
    <a href="#ảnh-chụp">Ảnh chụp</a> ·
    <a href="#cách-dùng">Cách dùng</a> ·
    <a href="#tự-build-từ-mã-nguồn">Tự build</a> ·
    <a href="#kiến-trúc">Kiến trúc</a> ·
    <a href="#ranh-giới-an-toàn">Ranh giới an toàn</a>
  </p>
</div>

<p align="center">
  <img src="docs/readme/playing-light.png" alt="tiktok-rs ở chế độ sáng đang phát một clip For You trong sân khấu, kèm feed, thanh điều khiển và nhãn nguồn phát" width="100%">
</p>

## Vì sao chọn tiktok-rs

Phần lớn ứng dụng TikTok trên desktop thực chất là trang web chạy trong một trình duyệt ẩn, kéo theo toàn bộ trọng lượng trang, cookie phiên và phần ký request đi kèm. tiktok-rs tự vẽ giao diện và tự giải mã media, nên từ khung hình đầu tiên đến mẫu âm thanh cuối cùng đều là một chương trình Rust native.

| | tiktok-rs | TikTok trên trình duyệt | Ứng dụng bọc WebView |
| --- | --- | --- | --- |
| Giao diện | widget egui native | trang web | trang web trong WebView |
| Chạy trình duyệt hay Electron | **không** | có | có |
| Ký request / `msToken` | chạy `webmssdk.js` công khai của TikTok trong QuickJS | JavaScript trong trang | JavaScript trong trang |
| Video và âm thanh | H.264 + AAC-LC native | codec của trình duyệt | codec của trình duyệt |
| Bộ nhớ đệm media | LRU có giới hạn trên đĩa | cache của trình duyệt | cache của trình duyệt |
| Đăng nhập | **không hỗ trợ** | có | có |

Sự đánh đổi này là có chủ đích: tiktok-rs chỉ đọc những gì các endpoint công khai, ẩn danh trả về. Khi không có kết nối mạng hoặc edge trả về thử thách WAF hay giới hạn tần suất, ứng dụng báo lỗi rõ ràng thay vì tìm cách vượt rào hay tự ý phát clip cục bộ; chỉ khi chạy `--offline`/`--fixture` hoặc truyền `--media` thì fixture/clip cục bộ mới được dùng.

## Mục lục

- [Vì sao chọn tiktok-rs](#vì-sao-chọn-tiktok-rs)
- [Tính năng](#tính-năng)
- [Ảnh chụp](#ảnh-chụp)
- [Cài đặt](#cài-đặt)
- [Cách dùng](#cách-dùng)
- [Tự build từ mã nguồn](#tự-build-từ-mã-nguồn)
- [Kiến trúc](#kiến-trúc)
- [Ranh giới an toàn](#ranh-giới-an-toàn)
- [Kiểm thử](#kiểm-thử)
- [Ghi chú](#ghi-chú)
- [Đóng góp](#đóng-góp)
- [Giấy phép](#giấy-phép)
- [Ghi nhận](#ghi-nhận)

## Tính năng

**Feed và dữ liệu đọc**
- **For You:** feed For You ẩn danh, hiển thị dưới dạng pager dọc với ảnh bìa, tác giả, chú thích, âm thanh và các chỉ số. Điều hướng bằng bàn phím và con lăn, có chế độ danh sách và lưới.
- **Bình luận, hồ sơ và tìm kiếm:** ngăn bình luận, header hồ sơ `@tiktok` và danh sách gợi ý, tất cả đọc qua cùng một client không danh tính.
- **Lỗi mạng rõ ràng:** lần chạy mặc định đọc trực tiếp các endpoint công khai và hiển thị thông báo lỗi kết nối đã bản địa hóa khi không có mạng hoặc edge từ chối, không tự chuyển sang fixture hay clip cục bộ. `--offline` và `--fixture` là cách tường minh để đọc fixture đã lưu, và Settings hiển thị lý do đã được lược bỏ thông tin.
- **Ảnh bìa:** ảnh JPEG/PNG/WebP được giải mã trong tiến trình và lưu đệm, nên cuộn feed không tải lại thứ đã có trên màn hình.

**Phát lại**
- **Video native:** demuxer ISO-BMFF tự viết đọc metadata và mẫu từ buffer tiến dần; H.264 được giải mã bằng OpenH264 và chuyển sang RGBA bằng đúng metadata màu VUI của luồng.
- **Âm thanh native:** AAC-LC được giải mã trong tiến trình và đưa ra thiết bị xuất mặc định, với null sink thời gian thực khi không có thiết bị. Đồng hồ âm thanh là đồng hồ chủ cho phần trình bày video.
- **Điều khiển:** play/pause, tua, tốc độ, âm lượng, tắt tiếng, lặp và tự chuyển bài, kèm thanh tiến trình, mốc thời gian và hàng đợi frame biết bỏ frame thay vì phình to.

**Streaming và bộ nhớ đệm media**
- **Tải liên tục tiến dần:** clip đang phát đi qua client CDN nằm trong allow-list bằng các yêu cầu HTTP `Range`. Metadata `ftyp`/`moov` được phân tích trước (kể cả `moov` nằm ở cuối tệp), khối 1,5-2 MiB đầu tiên giúp phát ngay, rồi worker tải liên tục nối tiếp từng khối 1,5-2 MiB từ đầu đến cuối cho tới khi trọn 100% tệp vào bộ nhớ đệm và cache (không chờ ngưỡng đệm phát). Tua ra ngoài vùng đã tải sẽ tạm ưu tiên tải khối tại keyframe đích bằng `Range` để phát ngay, sau đó tiếp tục tải nốt các phần còn thiếu; chuyển video hủy luồng hiện tại tức thì qua cờ `AtomicBool`. `200` khi đang nối tiếp sẽ thay toàn bộ buffer; `206` chỉ được tin khi `Content-Range` bắt đầu đúng vị trí yêu cầu; trần trong bộ nhớ là 64 MiB.
- **Bộ nhớ đệm LRU trên đĩa:** khi clip đã tải đủ, nó được ghi nguyên tử (`.part` + rename) vào cache 384 MiB, khóa bằng SHA-256 của item id, host và path, và bị loại theo `last_used_at`. Hạn mức chỉnh được từ 16 đến 4096 MiB.
- **Prefetch 5 item kế tiếp:** ảnh bìa và media của tối đa năm item phía trước được tải trước trong nền. Item ra khỏi cửa sổ hoặc lần chuyển item sẽ hủy job đang chạy ngay qua cờ hủy, và item đã lỗi không được thử lại, nên vuốt nhanh không tạo ra hàng đợi fetch.
- **Dự phòng trung thực:** URL hết hạn (`403`), thử thách hoặc container hỏng sẽ phát lại clip đã đệm nếu có, nếu không thì báo lỗi media và hiển thị ảnh bìa; không tự mở clip cục bộ. Nhãn trên sân khấu ghi rõ **streaming**, **cached** hoặc **Tệp cục bộ/Local file** (chỉ khi người dùng truyền `--media`), nên UI không giả vờ clip đang live khi không phải.
- **Phát lại offline:** `--offline` không mở socket, nhưng clip đã đệm từ phiên trước vẫn phát được; không có cache thì hiển thị ảnh bìa. `--offline --media <path>` phát tệp cục bộ được chỉ định.
- **Quản lý cache:** Settings › Dữ liệu và nền tảng hiển thị số mục, số byte và hạn mức, kèm nút xóa cache.

**Thư viện cục bộ và phím tắt**
- **Đã lưu, đã thích và lịch sử xem:** lưu trong SQLite trên thiết bị (`library_items`), chỉ cục bộ, không cần phiên và không đồng bộ máy chủ. Sidebar **Đã lưu / Lịch sử** có ba mục, nút bỏ lưu/bỏ thích và nút xóa lịch sử xem.
- **Tìm kiếm cục bộ:** trang Tìm kiếm lọc ngay các mục đã lưu, đã thích, đã xem và đã cache trên thiết bị (bỏ dấu tiếng Việt, không phân biệt hoa thường) song song với gợi ý thịnh hành công khai.
- **Phím tắt:** `Space` phát/tạm dừng, `↑`/`↓` hoặc `J`/`K` mục trước/sau, `←`/`→` lùi/tiến 5 giây, `M` tắt/bật tiếng, `L` thích/bỏ thích cục bộ, `C` bình luận, `H` ẩn/hiện chữ, `F` toàn màn hình, `?` mở bảng trợ giúp phím tắt, `Esc` đóng lớp phủ/bình luận/trạng thái. `Alt+←/→` lùi/tiến lịch sử route, `G` mở thư viện token, `Ctrl+K` tập trung ô tìm kiếm, `Tab` chuyển tiêu điểm với vòng focus rõ ràng. Phím tắt không kích hoạt khi đang gõ trong ô tìm kiếm.
- **Biểu tượng và bản phát hành Windows:** `crates/tiktok-rs/build.rs` tạo file `.ico` nhiều độ phân giải (16/24/32/48/64/128/256 px) từ `assets/icon/icon-256.png` và nhúng vào binary qua `winresource`, nên Explorer và taskbar hiển thị đúng biểu tượng; cửa sổ vẫn đặt biểu tượng qua `ViewportBuilder::with_icon`. Bản release dùng subsystem GUI của Windows (`windows_subsystem = "windows"`), nên không mở cửa sổ console khi chạy trực tiếp, trong khi `--help`, `--version`, `--caps`, `--bench` và các lệnh headless vẫn in ra terminal/pipe bình thường.
- **Tạm dừng tĩnh:** khi clip đã dừng ở trạng thái ổn định, worker giải mã và luồng âm thanh ngủ trên condvar thay vì thăm dò liên tục, và shell ngừng yêu cầu repaint cho tới khi có input, khung xem trước hoặc job nền cần đánh thức. Lúc đang phát, thời gian chờ được giới hạn để đồng hồ và vòng lặp vẫn chính xác.
- **Bộ nhớ ổn định:** ảnh bìa đã giải mã nằm trong cache LRU có giới hạn (64 mục và 32 MiB) và được chia sẻ giữa prefetch cửa sổ 5 item với dịch vụ media; shell chỉ giữ art, ảnh bìa, frame chờ và texture video của mục đang hoạt động cùng một mục mỗi bên.

**Desktop và phạm vi**
- **Giao diện và ngôn ngữ:** sáng và tối, panel kính với phương án đặc khi tắt, giảm chuyển động, và giao diện tiếng Việt/tiếng Anh.
- **Bench headless:** `--media-bench`, `--memory-bench`, `--bench` và `--live-probe` chạy không cần màn hình hay GPU, nên các số trong báo cáo tái lập được.
- **Đóng gói phát hành:** một workflow build tối ưu (`strip = "symbols"`, Windows MSVC liên kết CRT tĩnh) cho Windows, Linux và macOS, kiểm tra chính xác nội dung tar và chạy thử `--version`, chỉ đóng gói binary, `README.md` và `LICENSE`.

## Ảnh chụp

<p align="center">
  <img src="docs/readme/streaming-dark.png" alt="tiktok-rs ở chế độ tối, clip đang phát trực tiếp qua CDN với nhãn Phát trực tuyến" width="100%">
</p>

<p align="center">
  <img src="docs/readme/streaming-cached.png" alt="Cùng clip ở chế độ tối nhưng phát từ bộ nhớ đệm LRU trên đĩa với nhãn Đã lưu" width="49%">
  <img src="docs/readme/cache-settings.png" alt="Settings của tiktok-rs hiển thị mục Dữ liệu và nền tảng cùng bộ nhớ đệm media" width="49%">
</p>

## Cài đặt

Chưa có bộ cài đóng gói sẵn. Bản phát hành được tạo bởi
[`.github/workflows/release.yml`](.github/workflows/release.yml) khi có tag `v*`
(hoặc chạy thủ công) cho Windows x86_64 (MSVC), Linux x86_64 và macOS aarch64,
rồi đính kèm vào [bản phát hành mới nhất](https://github.com/nguyenphuquyet/tiktok-rs/releases/latest)
dưới dạng tarball gồm binary, `README.md` và `LICENSE`.

Trong lúc chưa có bản phát hành, hãy [tự build từ mã nguồn](#tự-build-từ-mã-nguồn).

## Cách dùng

Chạy binary không kèm tham số sẽ mở cửa sổ desktop và thử đọc dữ liệu công khai ẩn danh trực tiếp từ edge. Khi không có mạng, ứng dụng hiển thị lỗi kết nối kèm gợi ý kiểm tra mạng hoặc dùng `--offline`; ứng dụng không tự mở video cục bộ.

```sh
# Ứng dụng desktop (mặc định). Đọc trực tiếp từ edge, không tự dùng fixture/clip cục bộ.
cargo run -p tiktok-rs --features window

# Không mở socket: đọc fixture đã lưu; clip đã đệm từ trước vẫn phát được.
cargo run -p tiktok-rs --features window -- --offline

# Phát tệp MP4 cục bộ tường minh, dừng ở khung hình 1,5 giây.
cargo run -p tiktok-rs --features window -- \
  --offline --media tests/fixtures/media/testh264_3s.mp4 --paused --seek 1.5

# Cache media nhỏ hơn: 16..=4096 MiB, mặc định 384.
cargo run -p tiktok-rs --features window -- --cache-budget-mib 256
```

| Tham số | Ý nghĩa |
| --- | --- |
| `--offline` | Đọc fixture đã lưu và không mở socket; chỉ phát lại media đã đệm nếu có. |
| `--fixture <path>` | Đọc trang For You từ file fixture. |
| `--media <path>` / `--no-media` | Phát tệp MP4 cục bộ được chỉ định (nhãn Tệp cục bộ/Local file), hoặc tắt video. |
| `--seek <s>`, `--paused` | Vị trí bắt đầu và khung hình xem trước khi dừng. |
| `--audio <auto\|silent\|off>` | Thiết bị xuất, null sink thời gian thực, hoặc đồng hồ tường. |
| `--cache-budget-mib <n>` | Hạn mức bộ nhớ đệm media trên đĩa, tính bằng MiB. |
| `--screenshot <out.png>` | Vẽ shell ra PNG rồi thoát. |
| `--live-probe [--json]` | Kiểm tra live có giới hạn cho từng bề mặt đọc và media. |
| `--media-bench`, `--memory-bench`, `--bench` | Đo phát lại, bộ nhớ feed và render, không cần màn hình. |
| `--caps` | In bảng capability đã biên dịch. |

`--live-probe` chỉ báo trạng thái, nguồn gốc, số byte và độ trễ cho mỗi bề mặt.
Nó không bao giờ in URL, host hay query.

Thư viện cục bộ (đã lưu, đã thích, lịch sử xem) nằm trong cơ sở dữ liệu SQLite của ứng dụng và không bao giờ được gửi lên máy chủ. Ở cửa sổ, nhấn `?` để xem toàn bộ phím tắt; `--screenshot` dùng thư viện trong bộ nhớ nên không làm thay đổi dữ liệu thật trên máy.

## Tự build từ mã nguồn

Bạn cần Rust 1.89 trở lên (edition 2024) và một toolchain C cho mã nguồn OpenH264 đi kèm.

**Linux** cần thêm gói phát triển cho cửa sổ và âm thanh:

```sh
sudo apt-get install -y libasound2-dev libgl1-mesa-dev libwayland-dev \
  libx11-dev libx11-xcb-dev libxcb-render0-dev libxcb-shape0-dev \
  libxcb-xfixes0-dev libxcursor-dev libxi-dev libxkbcommon-dev libxrandr-dev \
  pkg-config
```

**Windows** build bằng toolchain MSVC; **macOS** cần Xcode command line tools. Sau đó:

```sh
git clone https://github.com/nguyenphuquyet/tiktok-rs.git
cd tiktok-rs

# Bản debug có cửa sổ.
cargo run -p tiktok-rs --features window

# Bản release. Đặt hai biến này để bỏ bước LTO/link lâu khi build local.
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo build --release --features window -p tiktok-rs
```

CI build và test với `--no-default-features`, nên không cần màn hình hay GPU để kiểm chứng workspace:

```sh
cargo fmt --all -- --check
cargo test --no-default-features
cargo clippy --all-targets --no-default-features -- -D warnings
cargo deny check
cargo audit
sh scripts/check-boundaries.sh
sh scripts/check-deps.sh
sh scripts/check-no-bypass.sh
```

## Kiến trúc

Workspace được chia sao cho mỗi ranh giới là một phụ thuộc lúc biên dịch.

| Crate | Trách nhiệm |
| --- | --- |
| `tiktok-core` | Mô hình capability, barrier và lỗi chính sách. Không I/O. |
| `tiktok-parser` | Phân tích HTML/island thuần. Không mạng, không đồng hồ. |
| `tiktok-web` | Transport, phân loại WAF, allow-list host, GET media và HTTP `Range`. |
| `tiktok-store` | Lưu trữ SQLite: asset, danh tính, thư viện cục bộ, chỉ mục cache media có giới hạn. |
| `tiktok-media` | Demux ISO-BMFF, giải mã OpenH264, chuyển màu VUI, engine phát lại. |
| `tiktok-ui` | Shell egui native: sân khấu, feed, ngăn kéo, điều khiển, phím tắt và thư viện cục bộ. |
| `tiktok-app` | Dịch vụ: client ẩn danh, feed, ảnh bìa, bình luận, hồ sơ, media + cache, thư viện cục bộ. |
| `tiktok-platform` | Lớp OS: đường dẫn ứng dụng, khóa instance. |
| `tiktok-telemetry` | Tracing và lược bỏ thông tin nhạy cảm. |
| `tiktok-rs` | Binary: shell desktop, CLI, bench headless. |

Thiết kế dựa trên vài quy tắc cứng: `tiktok-core` không I/O và không async;
`tiktok-ui` không bao giờ phụ thuộc `tiktok-web`, `tiktok-store` hay
`tiktok-media`; `tiktok-media` không mở socket; `tiktok-parser` không đọc đồng hồ.

## Ranh giới an toàn

Đây là client cấp nghiên cứu cho phần công khai, ẩn danh của TikTok Web. Dự án
cố ý **không** triển khai:

- viết lại hoặc giả lập chữ ký request (`X-Bogus`, `msToken`, `X-Gnarly`);
  phân trang For You chỉ chạy `webmssdk.js` công khai của TikTok trong QuickJS,
- tương tác CAPTCHA hay vượt WAF,
- WebView, `wry`, hay bất kỳ phiên trình duyệt nhúng nào,
- thu thập thông tin đăng nhập, bắt cookie hay crate phiên đăng nhập,
- thử lại khi gặp thử thách, giới hạn tần suất hay URL hết hạn.

Thông tin danh tính duy nhất được lưu là cookie `ttwid` ẩn danh mà các endpoint
công khai vốn đã trả về, nằm trong SQLite cục bộ. Media, ảnh bìa và bình luận
được đệm cục bộ; không có gì được gửi đi ngoài những request mà chính UI tạo ra.
Không có telemetry.

TikTok và ByteDance là thương hiệu của chủ sở hữu tương ứng. tiktok-rs không
liên kết, không được chứng thực và không được hỗ trợ bởi họ.

## Kiểm thử

Workspace có fixture và test tất định, nên lần chạy test mặc định không chạm mạng:

- `tiktok-store`: ghi/đọc, thứ tự loại LRU, touch khi đọc, xóa kèm dọn file mồ
  côi, file bị cắt cụt, khóa không hợp lệ, ghi quá hạn mức, di trú schema v4 và
  thư viện cục bộ (đã lưu, đã thích, lịch sử xem, tìm kiếm bỏ dấu).
- `tiktok-web`: nối tiếp `Range`, kiểm tra `Content-Range`, hủy, trần byte và
  allow-list host, chạy với `wiremock`.
- `tiktok-app`: cache hit không cần socket, tải liên tục tiến dần theo `Range`
  tới 100% tệp (metadata `moov` ở cuối tệp, ưu tiên seek keyframe rồi tải nốt
  phần thiếu, hủy giữa chừng), ghi cache khi tải xong, `403`, container hỏng,
  trần kích thước, cache ảnh bìa có giới hạn LRU và `LibraryService` cục bộ.
- `tiktok-media`: phát/seek/lặp/tốc độ, buffer thưa cho stream tiến dần, âm
  thanh AAC-LC, hàng đợi frame có giới hạn và tạm dừng/đánh thức worker cùng
  null sink bằng condvar.
- `tiktok-ui`: nhãn nguồn phát, panel cache, các test tương tác shell sẵn có,
  phím tắt (kể cả chặn khi đang gõ), bảng trợ giúp `?`, thư viện đã lưu/lịch sử
  và tìm kiếm cục bộ, điều khiển cửa sổ (maximize/restore/minimize/kéo,
  resize, fullscreen), spinner chờ frame đầu, không repaint khi đang dừng ổn
  định, cửa sổ cache theo mục đang xem, chạy qua các frame `egui` headless.

`cargo test` in ra số lượng thực tế. Báo cáo triển khai và gói nghiên cứu nằm
trên máy phát triển và không thuộc repository này.

## Ghi chú

- Giai đoạn 5 ở đây là streaming media, không phải giai đoạn bình luận/tìm
  kiếm/hồ sơ trong roadmap: phần lớn bề mặt đó đã có từ giai đoạn 2. Việc đổi
  thứ tự được ghi trong `implementation/PHASE5_REPORT.md` cục bộ.
- Giai đoạn 6 ở đây là thư viện cục bộ, tìm kiếm cục bộ, phím tắt và biểu tượng
  cửa sổ; phần polish/accessibility rộng hơn của roadmap vẫn để sau. Chi tiết
  nằm trong `implementation/PHASE6_REPORT.md` cục bộ (ngoài repository).
- Giai đoạn 7 ở đây là subsystem GUI và biểu tượng `.ico` nhiều độ phân giải
  cho binary Windows, tạm dừng tĩnh không repaint/thăm dò, giới hạn bộ nhớ ảnh
  bìa/texture, và đóng gói release kiểm chứng nội dung. Chi tiết nằm trong
  `implementation/PHASE7_REPORT.md` cục bộ (ngoài repository).
- Media nằm trong thư mục cache của nền tảng (`%LOCALAPPDATA%\tiktok-rs\cache\media`
  trên Windows, `$XDG_CACHE_HOME/tiktok-rs/media` trên Linux,
  `~/Library/Caches/tiktok-rs/media` trên macOS).
- Đường âm thanh dùng null sink thời gian thực khi không có thiết bị, nên bench
  headless đo đúng đồng hồ mà ứng dụng có cửa sổ dùng.

## Đóng góp

Issue và pull request đều được hoan nghênh. Trước khi mở, hãy chạy các cổng kiểm
tra ở [Kiểm thử](#kiểm-thử) và giữ nguyên các quy tắc ranh giới. Thay đổi thêm
bộ ký request tự viết hoặc thứ hai, xử lý CAPTCHA, WebView hay lưu thông tin
đăng nhập nằm ngoài phạm vi theo thiết kế.

## Giấy phép

`UNLICENSED`, bảo lưu mọi quyền. Không có giấy phép nào được cấp cho việc phân
phối lại hay tác phẩm phái sinh cho đến khi phần đánh giá pháp lý trong gói
nghiên cứu kết thúc. Không phân phối lại fixture, bản ghi hay tài liệu nghiên cứu.

Các thành phần bên thứ ba đi kèm giữ giấy phép riêng: egui và eframe
(MIT/Apache-2.0), OpenH264 (BSD-2-Clause, Cisco), Inter (OFL-1.1), Lucide (ISC)
và SQLite (public domain). `cargo deny` kiểm tra đồ thị phụ thuộc.

## Ghi nhận

- [ytm-rs](https://github.com/grapedjuice/ytm-rs) vì đã cho thấy một client nhạc
  desktop Rust native có thể mượt thế nào; bố cục README này theo mẫu đó.
- [egui](https://github.com/emilk/egui) và [eframe](https://github.com/emilk/egui/tree/master/crates/eframe).
- [openh264-rs](https://github.com/ralfbiedert/openh264-rs) và OpenH264 của Cisco.
- SQLite, rusqlite cùng hệ sinh thái HTTP và mật mã của Rust.
