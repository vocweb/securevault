# Dependency có bản vá cục bộ

## gpui-base 1.0.0

Nguồn gốc: [GPUI Kit](https://github.com/longbridge/gpui-kit), gói `gpui-base` 1.0.0 từ crates.io, SHA-256 archive:

```text
4c7a05a747520b5773fdb405b8b22aec17148831864905274dae850125d58783
```

Giữ nguyên [LICENSE-APACHE](gpui-base-1.0.0/LICENSE-APACHE). Các tệp thay đổi có thông báo sửa; [diff](../patches/gpui-base-1.0.0-selection-scroll.patch) ghi phần khác với nguồn gốc. Manifest ứng dụng dùng `[patch.crates-io]`, không yêu cầu sửa Cargo cache hoặc truy cập tài liệu riêng để build.

Bản vá ngăn vị trí cuộn hoãn của anchor ghi đè việc đưa head vào khung sau khi đặt vùng chọn. Giữ hướng chọn và để bố cục mới tính vị trí, thay vì bù pixel hoặc đoán theo frame cũ. Không đổi API công khai, giao thức dữ liệu hay dependency/feature của gói.

[Ca hồi quy native](../examples/selection_scroll_probe.rs) kiểm caret/vùng chọn trong viewport, chọn lại sau cuộn tay và giữ văn bản. Khi một bản upstream chính thức đã chứa sửa đổi và qua hồi quy, bỏ thư mục vendored cùng mục patch trong một lần cập nhật dependency được duyệt; không giữ hai cơ chế sửa song song.
