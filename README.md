<div align="center">
  <img src="assets/icon/icon.png" alt="Biểu tượng ứng dụng tiktok-rs" width="112">
  <h1>tiktok-rs</h1>
  <p><strong>TikTok Web trong một ứng dụng desktop native, nhanh và nhẹ.</strong></p>
  <p>Viết bằng Rust với egui, OpenH264 và pipeline ISO-BMFF tự viết. Không Electron, không trình phát trình duyệt bên dưới; chỉ mở một cửa sổ đăng nhập WebView riêng tư khi bạn chủ động bấm <strong>Đăng nhập</strong>.</p>

  <p>
    <a href="https://github.com/nguyenphuquyet/tiktok-rs/releases/latest"><img src="https://img.shields.io/github/v/release/nguyenphuquyet/tiktok-rs?style=flat-square&color=fe2c55" alt="Bản phát hành mới nhất"></a>
    <a href="https://github.com/nguyenphuquyet/tiktok-rs/releases"><img src="https://img.shields.io/github/downloads/nguyenphuquyet/tiktok-rs/total?style=flat-square&color=fe2c55" alt="Lượt tải"></a>
    <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-333?style=flat-square" alt="Nền tảng">
    <img src="https://img.shields.io/badge/phase-8-fe2c55?style=flat-square" alt="Giai đoạn 8">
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
| Chạy trình duyệt hay Electron | **không** (chỉ cửa sổ đăng nhập riêng tư khi cần) | có | có |
| Ký request / `msToken` | chạy `webmssdk.js` công khai của TikTok trong QuickJS | JavaScript trong trang | JavaScript trong trang |
| Video và âm thanh | H.264 + AAC-LC native | codec của trình duyệt | codec của trình duyệt |
| Bộ nhớ đệm media | LRU có giới hạn trên đĩa | cache của trình duyệt | cache của trình duyệt |
| Đăng nhập | cửa sổ WebView riêng tư (WebView2/WebKitGTK) khi bạn bấm **Đăng nhập** | có | có |

Sự đánh đổi này là có chủ đích: mặc định tiktok-rs vẫn đọc công khai, ẩn danh và không cần tài khoản. Khi bạn chủ động đăng nhập, ứng dụng mở một cửa sổ WebView riêng tư trỏ tới `https://www.tiktok.com`, chờ bạn tự hoàn tất đăng nhập (kể cả xác minh của TikTok) rồi chỉ lưu các cookie phiên cần thiết vào SQLite cục bộ. Phiên đó mở khóa các bề mặt cần tài khoản như Following, thống kê/lưới hồ sơ, thích, theo dõi, lưu, bình luận và đăng video qua các endpoint có ký của TikTok. Khi không có kết nối mạng hoặc edge trả về thử thách WAF hay giới hạn tần suất, ứng dụng báo lỗi rõ ràng thay vì tìm cách vượt rào hay tự ý phát clip cục bộ; chỉ khi chạy `--offline`/`--fixture` hoặc truyền `--media` thì fixture/clip cục bộ mới được dùng. Đăng xuất xóa cookie phiên khỏi SQLite và đưa ứng dụng về chế độ ẩn danh.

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
- **For You:** feed For You với pager dọc, ảnh bìa, tác giả, chú thích, âm thanh và các chỉ số. Điều hướng bằng bàn phím và con lăn, có chế độ danh sách và lưới; phân trang dùng `webmssdk.js` công khai chạy trong QuickJS.
- **Following:** feed người bạn theo dõi (và tải thêm theo con trỏ) chỉ mở khi đã đăng nhập; ở chế độ ẩn danh, route hiển thị lời nhắc đăng nhập và không mở socket.
- **Hồ sơ, bình luận và tìm kiếm:** ngăn bình luận tải theo từng mục khi mở (có trạng thái đang tải, lỗi, trống và thử lại; chế độ ngoại tuyến/fixture chỉ dùng bình luận đã đệm và không mở mạng), header hồ sơ `@tiktok` kèm thống kê và lưới video qua endpoint có phiên, danh sách gợi ý, và tìm kiếm: tìm kiếm cục bộ trên thư viện/đệm luôn hoạt động, còn kết quả trực tiếp từ TikTok dùng yêu cầu có ký `/api/search/general/full/` khi đã đăng nhập; khi chưa đăng nhập trang hiển thị lời nhắc đăng nhập và không gọi mạng, không giả “không có kết quả”.
- **Lỗi mạng rõ ràng:** lần chạy mặc định đọc trực tiếp các endpoint công khai và hiển thị thông báo lỗi kết nối đã bản địa hóa khi không có mạng hoặc edge từ chối, không tự chuyển sang fixture hay clip cục bộ. `--offline` và `--fixture` là cách tường minh để đọc fixture đã lưu, và Settings hiển thị lý do đã được lược bỏ thông tin.
- **Ảnh bìa:** ảnh JPEG/PNG/WebP được giải mã trong tiến trình và lưu đệm, nên cuộn feed không tải lại thứ đã có trên màn hình.

**Đăng nhập, tương tác và đăng video (Giai đoạn 8)**
- **Cửa sổ đăng nhập riêng tư:** nút **Đăng nhập** ở header hoặc trang Hồ sơ mở cửa sổ WebView (WebView2 trên Windows, WebKitGTK trên Linux) với thư mục dữ liệu riêng dưới hồ sơ ứng dụng, trỏ tới `https://www.tiktok.com`. Bạn tự đăng nhập trực tiếp trên cửa sổ đó; ứng dụng không đọc mật khẩu hay mã xác minh. Khi phát hiện cookie phiên (`sessionid`, `sid_tt`, `uid_tt` cùng các cookie phiên khác), cửa sổ tự đóng, cookie được lưu vào bảng `session_cookies` trong SQLite và thư mục WebView tạm được dọn. Trên macOS, cửa sổ đăng nhập báo chưa khả dụng.
- **Phiên bền vững và Đăng xuất:** phiên đã đăng nhập được khôi phục từ SQLite khi mở lại ứng dụng; **Đăng xuất** xóa cookie phiên khỏi SQLite và bộ nhớ, xóa hồ sơ WebView và trở về chế độ ẩn danh. Cookie phiên chỉ được gửi tới các host `tiktok.com` được duyệt, không bao giờ gửi tới CDN hay host bên thứ ba.
- **Tương tác thật có ký:** khi đã đăng nhập, thích/bỏ thích, theo dõi/bỏ theo dõi, lưu/bỏ lưu và gửi bình luận gọi các endpoint TikTok có ký (kèm cookie phiên, `X-CSRF-Token` và `X-Bogus`/`X-Gnarly`/`X-Dynosaur` do `webmssdk.js` công khai tạo trong QuickJS). Lỗi `status_code`, giới hạn tần suất và phiên hết hạn được hiển thị rõ ràng.
- **Tìm kiếm có ký:** khi đã đăng nhập, trang Tìm kiếm gửi từ khóa đã cắt khoảng trắng (tối đa 200 ký tự, từ chối ký tự điều khiển), `count` trong `1..=30` tới `/api/search/general/full/` với `aid=1988`, `search_source=normal_search`, `device_platform=web_pc` qua `webmssdk.js` trong QuickJS. Kết quả video và tài khoản được phân tích khoan dung, kèm trạng thái đang tải/lỗi/thử lại/trống rõ ràng. Phản hồi rỗng `200` được báo là bị chặn bởi attestation, không bao giờ bị coi là “không có kết quả”.
- **Đăng video MP4:** route Upload cho phép chọn tệp MP4 bằng hộp thoại native khi đã đăng nhập, rồi đi qua chuỗi project create, upload auth, khối VOD có ký, hoàn tất và publish video qua endpoint có ký. Tệp không được gửi tới host ngoài allow-list.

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
- **Đã lưu, đã thích và lịch sử xem:** lưu trong SQLite trên thiết bị (`library_items`). Ở chế độ ẩn danh, thích/lưu/bình luận ghi cục bộ và không mở socket; khi đã đăng nhập, thao tác xã hội gửi lên máy chủ qua endpoint có ký. Sidebar **Đã lưu / Lịch sử** có ba mục, nút bỏ lưu/bỏ thích và nút xóa lịch sử xem.
- **Tìm kiếm cục bộ:** trang Tìm kiếm lọc ngay các mục đã lưu, đã thích, đã xem và đã cache trên thiết bị (bỏ dấu tiếng Việt, không phân biệt hoa thường) song song với gợi ý thịnh hành công khai.
- **Phím tắt:** `Space` phát/tạm dừng, `↑`/`↓` hoặc `J`/`K` mục trước/sau, `←`/`→` lùi/tiến 5 giây, `M` tắt/bật tiếng, `L` thích/bỏ thích, `C` bình luận, `H` ẩn/hiện chữ, `F` toàn màn hình, `?` mở bảng trợ giúp phím tắt, `Esc` đóng lớp phủ/bình luận/trạng thái. `Alt+←/→` lùi/tiến lịch sử route, `G` mở thư viện token, `Ctrl+K` tập trung ô tìm kiếm, `Tab` chuyển tiêu điểm với vòng focus rõ ràng. Phím tắt không kích hoạt khi đang gõ trong ô tìm kiếm.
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

Chạy binary không kèm tham số sẽ mở cửa sổ desktop và thử đọc dữ liệu công khai ẩn danh trực tiếp từ edge. Khi không có mạng, ứng dụng hiển thị lỗi kết nối kèm gợi ý kiểm tra mạng hoặc dùng `--offline`; ứng dụng không tự mở video cục bộ. Muốn dùng Following, thống kê/lưới hồ sơ, tìm kiếm trực tiếp, thích, theo dõi, lưu, bình luận hay đăng video, hãy bấm **Đăng nhập** trong header hoặc trang Hồ sơ để mở cửa sổ đăng nhập riêng tư (Windows/Linux).

```sh
# Ứng dụng desktop (mặc định, bật cửa sổ). Đọc trực tiếp từ edge, không tự dùng fixture/clip cục bộ.
cargo run -p tiktok-rs

# Bản headless không kéo WebView/GPU: CLI, fixture, bench và kiểm thử không cần màn hình.
cargo run -p tiktok-rs --no-default-features -- --version

# Không mở socket: đọc fixture đã lưu; clip đã đệm từ trước vẫn phát được.
cargo run -p tiktok-rs -- --offline

# Phát tệp MP4 cục bộ tường minh, dừng ở khung hình 1,5 giây.
cargo run -p tiktok-rs -- \
  --offline --media tests/fixtures/media/testh264_3s.mp4 --paused --seek 1.5

# Cache media nhỏ hơn: 16..=4096 MiB, mặc định 384.
cargo run -p tiktok-rs -- --cache-budget-mib 256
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

Thư viện cục bộ (đã lưu, đã thích, lịch sử xem) và cookie phiên đăng nhập nằm trong cơ sở dữ liệu SQLite của ứng dụng trên thiết bị. Ở chế độ ẩn danh, thư viện không bao giờ được gửi lên máy chủ; chỉ khi đã đăng nhập và bạn thực hiện thao tác xã hội thì yêu cầu có ký mới được gửi tới endpoint TikTok. Ở cửa sổ, nhấn `?` để xem toàn bộ phím tắt; `--screenshot` dùng thư viện trong bộ nhớ nên không làm thay đổi dữ liệu thật trên máy.

## Tự build từ mã nguồn

Bạn cần Rust 1.89 trở lên (edition 2024) và một toolchain C cho mã nguồn OpenH264 đi kèm.

**Linux** cần thêm gói phát triển cho cửa sổ, WebKitGTK (cửa sổ đăng nhập) và âm thanh:

```sh
sudo apt-get install -y libasound2-dev libgl1-mesa-dev libwayland-dev \
  libx11-dev libx11-xcb-dev libxcb-render0-dev libxcb-shape0-dev \
  libxcb-xfixes0-dev libxcursor-dev libxi-dev libxkbcommon-dev libxrandr-dev \
  libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev pkg-config
```

**Windows** build bằng toolchain MSVC (cửa sổ đăng nhập dùng WebView2 runtime có sẵn trên Windows 10/11); **macOS** cần Xcode command line tools, còn cửa sổ đăng nhập riêng tư hiện chỉ hỗ trợ Windows và Linux. Sau đó:

```sh
git clone https://github.com/nguyenphuquyet/tiktok-rs.git
cd tiktok-rs

# Bản debug có cửa sổ (tính năng window là mặc định).
cargo run -p tiktok-rs

# Bản release. Đặt hai biến này để bỏ bước LTO/link lâu khi build local.
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo build --release --features window -p tiktok-rs
```

CI kiểm chứng workspace ở chế độ headless (`--no-default-features`) và đồng thời biên dịch, kiểm thử và clippy binary có `--features window` trên Linux:

```sh
cargo fmt --all -- --check
cargo test --no-default-features
cargo clippy --all-targets --no-default-features -- -D warnings
cargo test -p tiktok-rs --all-targets --features window
cargo clippy -p tiktok-rs --all-targets --features window -- -D warnings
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
| `tiktok-web` | Transport, phân loại WAF, allow-list host, GET media, HTTP `Range`, cookie phiên theo host, CSRF và các endpoint có ký (đọc, tương tác, upload). |
| `tiktok-store` | Lưu trữ SQLite: asset, danh tính, thư viện cục bộ, chỉ mục cache media có giới hạn và bảng `session_cookies` riêng. |
| `tiktok-media` | Demux ISO-BMFF, giải mã OpenH264, chuyển màu VUI, engine phát lại. |
| `tiktok-ui` | Shell egui native: sân khấu, feed, ngăn kéo, điều khiển, phím tắt và thư viện cục bộ. |
| `tiktok-app` | Dịch vụ: client ẩn danh/có phiên, feed, Following, ảnh bìa, bình luận, hồ sơ (chi tiết + lưới video), media + cache, thư viện cục bộ, tương tác xã hội và upload MP4. |
| `tiktok-platform` | Lớp OS: đường dẫn ứng dụng, hồ sơ WebView riêng tư, khóa instance. |
| `tiktok-telemetry` | Tracing và lược bỏ thông tin nhạy cảm. |
| `tiktok-rs` | Binary: shell desktop, cửa sổ đăng nhập WebView riêng tư, CLI, bench headless. |

Thiết kế dựa trên vài quy tắc cứng: `tiktok-core` không I/O và không async;
`tiktok-ui` không bao giờ phụ thuộc `tiktok-web`, `tiktok-store` hay
`tiktok-media`; `tiktok-media` không mở socket; `tiktok-parser` không đọc đồng hồ.

## Ranh giới an toàn

Đây là client desktop cho TikTok Web: đọc công khai ẩn danh mặc định, và khi
người dùng chủ động đăng nhập thì dùng một cửa sổ WebView riêng tư được duyệt.
Dự án cố ý **không** triển khai:

- viết lại hoặc giả lập chữ ký request (`X-Bogus`, `msToken`, `X-Gnarly`);
  cả đọc lẫn tương tác/upload đều chạy `webmssdk.js` công khai của TikTok trong
  QuickJS,
- tương tác CAPTCHA hay vượt WAF/giới hạn tần suất,
- trình duyệt nhúng cho giao diện, trình phát hay tự động hóa (không Electron,
  không `tauri`, không WebDriver/Selenium/Playwright); `wry`/`tao` chỉ là phụ
  thuộc tùy chọn của binary `tiktok-rs` để mở cửa sổ đăng nhập khi người dùng
  bấm **Đăng nhập**,
- thu thập mật khẩu, mã xác minh hay cookie jar dùng chung; cửa sổ đăng nhập
  chạy với thư mục dữ liệu riêng dưới hồ sơ ứng dụng và bị dọn sau khi đăng
  nhập hoặc đăng xuất,
- gửi cookie phiên tới CDN, host upload hay bất kỳ tên miền nào ngoài
  `tiktok.com`,
- thử lại khi gặp thử thách, giới hạn tần suất hay URL hết hạn.

Thông tin phiên duy nhất được lưu là cookie `ttwid` ẩn danh mà các endpoint
công khai vốn đã trả về và, khi bạn đăng nhập, các cookie phiên TikTok cần
thiết nằm trong bảng `session_cookies` riêng của SQLite cục bộ; **Đăng xuất**
xóa sạch bảng này. Media, ảnh bìa và bình luận được đệm cục bộ; không có gì
được gửi đi ngoài những request mà chính UI tạo ra. Không có telemetry hay
keyring. Ứng dụng chỉ lưu phiên đã đăng nhập sau khi bạn đăng nhập thành công
trong cửa sổ riêng tư và không bao giờ đọc hay lưu mật khẩu.

TikTok và ByteDance là thương hiệu của chủ sở hữu tương ứng. tiktok-rs không
liên kết, không được chứng thực và không được hỗ trợ bởi họ.

## Kiểm thử

Workspace có fixture và test tất định, nên lần chạy test mặc định không chạm mạng:

- `tiktok-store`: ghi/đọc, thứ tự loại LRU, touch khi đọc, xóa kèm dọn file mồ
  côi, file bị cắt cụt, khóa không hợp lệ, ghi quá hạn mức, di trú schema v5,
  thư viện cục bộ (đã lưu, đã thích, lịch sử xem, tìm kiếm bỏ dấu) và vòng đời
  bảng `session_cookies` (thêm/thay/xóa, không bảng nào khác chứa cột kiểu bí
  mật).
- `tiktok-web`: nối tiếp `Range`, kiểm tra `Content-Range`, hủy, trần byte, allow-
  list host, cookie phiên chỉ theo host `tiktok.com`, header CSRF và endpoint có
  ký, chạy với `wiremock`.
- `tiktok-app`: cache hit không cần socket, tải liên tục tiến dần theo `Range`
  tới 100% tệp (metadata `moov` ở cuối tệp, ưu tiên seek keyframe rồi tải nốt
  phần thiếu, hủy giữa chừng), ghi cache khi tải xong, `403`, container hỏng,
  trần kích thước, cache ảnh bìa có giới hạn LRU, `LibraryService` cục bộ và bộ
  test `mock_server` cho Phase 8: phiên lưu bền + cookie không tới CDN, tự ký
  request, Following/phân trang, hồ sơ chi tiết + lưới video, like/follow/
  bookmark/comment có ký + lỗi `status_code`/429/ẩn danh bị chặn, tìm kiếm có ký
  (thành công, lỗi và không mở socket khi thiếu phiên), và chuỗi upload MP4 qua
  VOD/publish.
- `tiktok-media`: phát/seek/lặp/tốc độ, buffer thưa cho stream tiến dần, âm
  thanh AAC-LC, hàng đợi frame có giới hạn và tạm dừng/đánh thức worker cùng
  null sink bằng condvar.
- `tiktok-ui`: nhãn nguồn phát, panel cache, các test tương tác shell sẵn có,
  phím tắt (kể cả chặn khi đang gõ), bảng trợ giúp `?`, thư viện đã lưu/lịch sử
  và tìm kiếm cục bộ, trạng thái tìm kiếm có ký (đăng nhập, đang tải, kết quả,
  lỗi/thử lại, trống), bình luận tải theo nhu cầu từng mục và thử lại, điều
  khiển cửa sổ (maximize/restore/minimize/kéo, resize, fullscreen), spinner chờ
  frame đầu, không repaint khi đang dừng ổn định, cửa sổ cache theo mục đang
  xem, chạy qua các frame `egui` headless.
- `tiktok-rs`: kiểm tra chuẩn hóa cookie phiên, capability map, lỗi đăng nhập/
  tương tác đã bản địa hóa và CLI `--caps`/`--version` ở cả hai bộ tính năng.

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
- Giai đoạn 8 ở đây là cửa sổ đăng nhập WebView riêng tư do người dùng chủ động
  mở (Windows WebView2, Linux WebKitGTK), phiên lưu trong SQLite với bảng
  `session_cookies` riêng và **Đăng xuất** xóa sạch, Following, thống kê/lưới
  hồ sơ, tương tác xã hội thật có ký/CSRF, tìm kiếm có ký khi đã đăng nhập,
  bình luận tải theo nhu cầu, và chọn/đăng video MP4. Chế độ
  `--no-default-features` vẫn headless hoàn toàn và không kéo `wry`/`tao`/`rfd`.
  Chi tiết nằm trong `implementation/PHASE8_REPORT.md` cục bộ (ngoài repository).
- Phiên đăng nhập và thư mục WebView tạm nằm trong thư mục dữ liệu ứng dụng
  (`%LOCALAPPDATA%\tiktok-rs\...` trên Windows, `$XDG_DATA_HOME/tiktok-rs/...`
  trên Linux, `~/Library/Application Support/tiktok-rs/...` trên macOS).
- Media nằm trong thư mục cache của nền tảng (`%LOCALAPPDATA%\tiktok-rs\cache\media`
  trên Windows, `$XDG_CACHE_HOME/tiktok-rs/media` trên Linux,
  `~/Library/Caches/tiktok-rs/media` trên macOS).
- Đường âm thanh dùng null sink thời gian thực khi không có thiết bị, nên bench
  headless đo đúng đồng hồ mà ứng dụng có cửa sổ dùng.

## Đóng góp

Issue và pull request đều được hoan nghênh. Trước khi mở, hãy chạy các cổng kiểm
tra ở [Kiểm thử](#kiểm-thử) và giữ nguyên các quy tắc ranh giới. Thay đổi thêm
bộ ký request tự viết hoặc thứ hai, xử lý CAPTCHA/vượt WAF, trình duyệt nhúng
cho giao diện/phát lại, trình điều khiển tự động hóa, cookie jar dùng chung hay
keyring nằm ngoài phạm vi theo thiết kế. Cửa sổ đăng nhập WebView phải tiếp tục
chỉ được mở bởi hành động người dùng, dùng thư mục dữ liệu riêng và bị dọn sau
khi đăng nhập/đăng xuất.

## Giấy phép

`UNLICENSED`, bảo lưu mọi quyền. Không có giấy phép nào được cấp cho việc phân
phối lại hay tác phẩm phái sinh cho đến khi phần đánh giá pháp lý trong gói
nghiên cứu kết thúc. Không phân phối lại fixture, bản ghi hay tài liệu nghiên cứu.

Các thành phần bên thứ ba đi kèm giữ giấy phép riêng: egui và eframe
(MIT/Apache-2.0), `wry`/`tao` và `rfd` (MIT/Apache-2.0), OpenH264
(BSD-2-Clause, Cisco), Inter (OFL-1.1), Lucide (ISC) và SQLite (public domain).
`cargo deny` kiểm tra đồ thị phụ thuộc.

## Ghi nhận

- [ytm-rs](https://github.com/grapedjuice/ytm-rs) vì đã cho thấy một client nhạc
  desktop Rust native có thể mượt thế nào; bố cục README này theo mẫu đó.
- [egui](https://github.com/emilk/egui) và [eframe](https://github.com/emilk/egui/tree/master/crates/eframe).
- [openh264-rs](https://github.com/ralfbiedert/openh264-rs) và OpenH264 của Cisco.
- SQLite, rusqlite cùng hệ sinh thái HTTP và mật mã của Rust.
