# <img src="src/securevault/assets/logo/securevault.svg" width="40" alt=""> SecureVault

[English](README.md) · Tiếng Việt

[![Đã biên dịch R1 trên máy cục bộ, không phải CI](https://img.shields.io/badge/local_R1_build-passed-287745)](#phát-triển)
[![Phiên bản mã nguồn 0.1.0-beta.1](https://img.shields.io/badge/source-v0.1.0--beta.1-2563eb)](src/securevault/Cargo.toml)
[![GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-7057a8)](LICENSE)
[![Số sao trên GitHub](https://img.shields.io/github/stars/vocweb/securevault?style=flat)](https://github.com/vocweb/securevault)
[![Tải từ GitHub Releases](https://img.shields.io/badge/T%E1%BA%A3i_v%E1%BB%81-GitHub_Releases-2563eb)](https://github.com/vocweb/securevault/releases)

SecureVault là trình soạn thảo ngoại tuyến dành cho người lưu ghi chú và mã nguồn trên máy tính. Bạn có thể mở ngay thư mục đang dùng, tìm nội dung trong nhiều tệp và xem trước Markdown khi gõ. Bạn không cần tài khoản hay kết nối mạng để soạn thảo.

> **R1 chưa mã hóa tệp và bản nháp khôi phục.** Ai có quyền đọc các tệp này trên đĩa đều có thể xem nội dung.

## Tải về

Xem các bản đã phát hành trên [GitHub Releases](https://github.com/vocweb/securevault/releases). Với R1 beta, chọn DMG cho máy Mac dùng chip Apple, ZIP cho Windows x64 hoặc AppImage cho Linux x64. Nếu chưa có gói tải về, bạn có thể [biên dịch từ mã nguồn](#cài-đặt-và-chạy-từ-mã-nguồn).

Bản beta chưa được Apple công chứng và không có chữ ký nhà phát hành trên Windows. Hệ điều hành có thể chặn ứng dụng. Trước khi mở, hãy so mã SHA-256 của tệp đã tải với mã trong `SHA256SUMS` của cùng bản phát hành.

![SecureVault trên macOS với cây thư mục, mã nguồn Markdown và bản xem trước gồm danh sách việc cần làm, bảng thông số chụp ảnh và đoạn mã Rust](securevault-preview.png)

## Tính năng

- Mở cùng một tệp ở hai khung và chỉnh sửa từ khung nào cũng được.
- Tìm và thay thế trong cả thư mục, kể cả khi dùng biểu thức chính quy.
- Xem trước Markdown ngay bên cạnh nội dung đang soạn, trước khi lưu. Bản xem trước hiển thị ảnh trên máy và bỏ qua ảnh từ mạng.
- Khôi phục bản nháp sau khi ứng dụng thoát đột ngột. Bạn có thể xem lại nội dung trước khi lưu đè lên tệp gốc.
- Chuyển giữa tiếng Việt và tiếng Anh, đổi phím tắt hoặc nhập giao diện Zed từ tệp JSON trên máy.

## Cài đặt và chạy từ mã nguồn

Cài Git và [rustup](https://rustup.rs/). Dự án dùng [Rust 1.100.1](src/securevault/rust-toolchain.toml). Bạn cần môi trường đồ họa và bộ công cụ phù hợp với hệ điều hành:

| Môi trường đã chạy thử | Công cụ biên dịch và yêu cầu đồ họa |
| --- | --- |
| macOS trên Apple silicon | Xcode kèm macOS SDK và bộ công cụ Metal. |
| Windows x64 | Visual Studio Build Tools với mục Desktop development with C++ (MSVC) và Windows SDK. |
| Ubuntu x64 qua WSLg | Bộ biên dịch C/C++, `pkg-config`, trình điều khiển đồ họa và phiên Wayland hoặc X11. Hộp thoại chọn tệp cần `xdg-desktop-portal` và một gói hỗ trợ như `xdg-desktop-portal-gtk`. |

Lần biên dịch đầu cần mạng để tải Rust và các thư viện qua Cargo. Để thử nhánh phát triển công khai, chạy:

```sh
git clone --branch develop https://github.com/vocweb/securevault.git
cd securevault/src/securevault
cargo run --locked -- Cargo.toml
```

Ảnh và danh sách tính năng ở trên mô tả bản R1 đang phát triển. Nhánh `develop` công khai có thể chưa có đủ các thay đổi này. Nếu đã có bản mã nguồn kèm README này, bạn chỉ cần chạy các lệnh Cargo trong `src/securevault` của bản đó.

## Dùng thử

Hãy đóng ứng dụng trước khi thử ví dụ tiếp theo. Cargo chuyển đường dẫn sau dấu `--` cho SecureVault.

```sh
cargo run --locked -- .
```

Dùng phím mở nhanh để mở `src/main.rs`. Tìm `Workspace` trong cả thư mục rồi chọn một kết quả để nhảy đến dòng khai báo hoặc nơi dùng tên này.

```sh
cargo run --locked -- ../../README.md
```

Nếu bản mã nguồn có README này, hãy mở bản xem trước Markdown rồi sửa một tiêu đề. Khung bên cạnh cập nhật ngay cả khi bạn chưa lưu. Hoàn tác để giữ nguyên nội dung ban đầu.

| Thao tác | macOS | Windows và Linux |
| --- | --- | --- |
| Mở nhanh | `Cmd+P` | `Ctrl+P` |
| Tìm trong thư mục làm việc | `Cmd+Shift+F` | `Ctrl+Shift+F` |
| Xem trước Markdown | `Cmd+Shift+V` | `Ctrl+Shift+V` |
| Mở bảng lệnh | `Cmd+Shift+P` | `Ctrl+Shift+P` |
| Mở cài đặt | `Cmd+,` | `Ctrl+,` |

Chạy `cargo run --locked` không kèm đường dẫn để mở lại phiên trước. SecureVault không cần tệp `.env` hay khóa API. Để đặt độ rộng tab bằng hai khoảng trắng cho một thư mục, lưu nội dung sau vào `.securevault/settings.json` trong thư mục đó rồi mở thư mục bằng SecureVault:

```json
{
  "tab_size": 2
}
```

## Phát triển

Ứng dụng Rust chạy trong một tiến trình trên máy. GPUI Kit hiển thị trình soạn thảo. Phần quản lý không gian làm việc kết nối các tab và khung với thao tác đọc, ghi tệp.

```text
src/securevault/
├── assets/          Biểu tượng, bản dịch, giao diện và danh mục ngôn ngữ
├── src/
│   ├── main.rs      Điểm khởi động ứng dụng
│   ├── ui/          Cửa sổ, trình đơn và màn hình cài đặt
│   ├── workspace/   Tab, điều hướng, xem trước và hộp thoại lưu
│   ├── local/       Đọc ghi tệp và khôi phục bản nháp
│   ├── search/      Tìm kiếm văn bản
│   └── settings/    Cấu hình và phím tắt
└── tests/           Kiểm thử hiển thị tài liệu và đọc ghi tệp
```

Từ `src/securevault`, chạy lệnh đầu nếu bộ công cụ Rust còn thiếu rustfmt hoặc Clippy. Các lệnh tiếp theo kiểm tra định dạng, phân tích mã, chạy kiểm thử và biên dịch bản tối ưu:

```sh
rustup component add rustfmt clippy
cargo fmt --check
cargo clippy --locked --lib --bin securevault -- -D warnings
cargo test --locked --lib --bin securevault --test document_views --test editor_io
cargo build --locked --release --bin securevault
```

Chạy `target/release/securevault` (trên Windows là `target\release\securevault.exe`). Nếu máy đã có đủ bộ công cụ và thư viện trong bộ nhớ đệm, bạn có thể thêm `--offline` vào lệnh biên dịch của Cargo. Huy hiệu đầu trang ghi nhận lần biên dịch R1 trên máy cục bộ, không phản ánh trạng thái CI hay xác nhận bản phát hành đã ký.

## Xử lý lỗi và lộ trình

**Cargo báo `unstable library feature`.** Chạy `rustc -V` trong `src/securevault`. Nếu phiên bản khác với phiên bản dự án yêu cầu, hãy kiểm tra xem `cargo` và `rustc` có trỏ đến bộ công cụ của rustup thay vì bản cài sẵn trên hệ thống không.

**Ubuntu không hiện hộp thoại chọn tệp.** Kiểm tra xem dịch vụ `xdg-desktop-portal` và gói hỗ trợ đã chạy trong phiên đồ họa chưa. Bạn vẫn có thể mở tệp bằng cách truyền trực tiếp đường dẫn khi chạy ứng dụng.

**Lệnh Lưu tất cả dừng giữa chừng.** SecureVault dừng ở lỗi đầu tiên hoặc khi bạn hủy thao tác. Các tệp đã lưu trước đó vẫn giữ nội dung mới. Hãy xử lý lỗi hoặc chọn nơi lưu, sau đó lưu các tab còn lại.

**Tôi có thể cất tệp riêng tư trong kho mã hóa chưa?** R1 chỉ soạn thảo tệp văn bản thông thường và hỗ trợ tối đa hai khung. R2 dự kiến bổ sung kho mã hóa trên máy, lưu tệp nhị phân, sao lưu và khôi phục. Phạm vi mã hóa chỉ bao gồm bản trong kho, không bao gồm tệp gốc hay bản đã xuất ra ngoài.

## Đóng góp và cộng đồng

Bạn có thể [báo lỗi hoặc đề xuất tính năng trên GitHub Issues](https://github.com/vocweb/securevault/issues). Khi báo lỗi, hãy ghi hệ điều hành, mã commit, các bước tái hiện, kết quả mong đợi và kết quả thực tế. Khi đề xuất tính năng, hãy mô tả việc bạn muốn làm. Dùng dữ liệu giả lập và xóa đường dẫn cá nhân, thông tin đăng nhập cùng nội dung riêng tư khỏi ảnh và nhật ký.

Nếu có quyền mở pull request, hãy tạo nhánh từ `develop`, chẳng hạn `fix/markdown-preview`. Viết thông điệp commit bằng tiếng Anh, ví dụ `fix(preview): keep the active document in view`. Mỗi PR vào `develop` nên tập trung vào một thay đổi, kèm liên kết đến issue, kết quả kiểm tra và ảnh nếu có thay đổi giao diện. Nếu GitHub giới hạn quyền tạo PR, hãy trao đổi về bản sửa trong issue trước.

Khi góp ý, hãy tập trung vào nội dung thay đổi. Tôn trọng người đóng góp, không công kích cá nhân và không đăng thông tin riêng tư của người khác.

## Giấy phép và ghi nhận

Bạn có quyền sử dụng, sửa đổi và phân phối lại SecureVault theo [GNU GPL phiên bản 3](LICENSE) hoặc bất kỳ phiên bản mới hơn nào do Free Software Foundation công bố (`GPL-3.0-or-later`). Khi phân phối bản nhị phân, bạn cần tuân thủ các điều khoản GPL về cung cấp mã nguồn tương ứng và giữ lại thông báo bản quyền.

[@vocweb](https://github.com/vocweb) và [những người đóng góp cho SecureVault](https://github.com/vocweb/securevault/graphs/contributors) phát triển ứng dụng với [GPUI Kit](https://github.com/longbridge/gpui-kit), [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) và [Lucide](https://lucide.dev/). SecureVault tham khảo cách [Zed](https://github.com/zed-industries/zed) xử lý thao tác soạn thảo và dùng trình soạn thảo của GPUI Kit, không dùng lõi trình soạn thảo của Zed.

Các thành phần bên thứ ba giữ giấy phép riêng. Xem thông báo dành cho [thư viện](src/securevault/THIRD_PARTY_NOTICES.txt), [nền tảng](src/securevault/THIRD_PARTY_NOTICES_PLATFORMS.txt), [bộ phân tích cú pháp](src/securevault/THIRD_PARTY_NOTICES_GRAMMARS.txt), [dự án gốc](src/securevault/THIRD_PARTY_NOTICES_UPSTREAM.txt) và [công cụ phát triển](src/securevault/THIRD_PARTY_NOTICES_DEV.txt).
