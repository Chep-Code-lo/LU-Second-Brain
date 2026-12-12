# Phạm vi bảo mật của Unified LU

**Chỉ thử nghiệm với dữ liệu giả hoặc không nhạy cảm.** Việc cài đặt cá nhân không thay đổi kết quả nghiệm thu. Bản tùy biến chưa đạt điều kiện production hoặc xử lý dữ liệu nhạy cảm.

## Những gì người dùng cần biết

- Chat thông thường có thể dùng mạng, provider và công cụ theo cấu hình. Không dán tài liệu bảo vệ vào chat thường, MCP, shell hay dịch vụ bên ngoài.
- Luồng bảo vệ kiểm tra quyền native, project, thời hạn và thu hồi. Worker dùng AppContainer, kiểm tra bộ lọc mạng Windows, AF_UNIX và PID của đầu bên kia. Nếu kiểm tra thất bại, dừng và giữ nguyên cơ chế bảo vệ.
- SQLCipher bảo vệ dữ liệu lưu trên đĩa. DPAPI CurrentUser phụ thuộc tài khoản và môi trường Windows. Các namespace cùng SID không chứng minh cách ly giữa hai tài khoản.
- Giữ khóa riêng, mật khẩu và token trong vault. Không đưa chúng vào ghi chú, prompt, ảnh chụp, issue hoặc commit.
- Sau phiên hãy khóa workspace. Không có cam kết xóa sạch RAM, VRAM, pagefile, hibernation hay crash dump. Hash của nguồn không xác nhận tính đúng đắn của câu trả lời.

## Mức bằng chứng hiện tại

| Trạng thái | Hạng mục |
|---|---|
| OPEN | Browser, caller và command. SQLite, WAL và SHM. DPAPI key, witness và sai tài khoản. Đánh giá bảo mật độc lập. |
| HOLD | So sánh hiệu năng với baseline hợp lệ. Diễn tập phục hồi sạch và rollback. |
| Một phần | Chặn egress trong phạm vi đã thử. MCP, tool và transcript có bằng chứng native và mã nguồn. Thu hồi ngay trước commit mới kiểm tra native. |
| Một phần | Dấu vết plaintext mới kiểm tra qua fixture. Khôi phục staging còn thiếu bằng chứng khi khởi động bản đóng gói và khi thiết bị lưu trữ lỗi. |

Đã có kiểm tra cá nhân với một câu hỏi tổng hợp, đọc lại hội thoại trong cùng phiên và khóa lại. Kết quả đó không chứng minh phục hồi qua restart, loại trừ khỏi export hay chặn mọi đường mạng.

## Khi có sự cố

Dừng ghi, khóa workspace và dùng **Quit LU**. Giữ nguyên backup, khóa, witness và dữ liệu phát sinh. Không ghi đè profile bằng DB thử. Báo riêng cho người quản lý repo bằng mô tả đã loại dữ liệu cá nhân và ví dụ tổng hợp. Với thành phần gốc, tham khảo [chính sách upstream](UPSTREAM-SECURITY.md).
