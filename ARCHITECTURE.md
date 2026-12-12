# Kiến trúc Unified LU

[README](README.md) · [Bảo mật](SECURITY.md) · [Mã Rust của Second Brain](src-tauri/memory-pilot/src/)

## Ranh giới xử lý

Ứng dụng desktop dùng giao diện React và TypeScript, WebView2 trên Windows và Tauri để gọi Rust. Second Brain dùng lệnh native có kiểm tra cửa sổ gọi, mục đích và thời hạn cấp quyền. Project trong kho native có phạm vi riêng, không tự động ánh xạ từ cuộc trò chuyện thông thường.

```mermaid
flowchart TB
    LU["Locally Uncensored"] --> O["Ordinary Chat"]
    O --> OP["Provider local hoặc remote"]
    O --> T["Agent và MCP theo quyền"]
    O --> OS["Kho chat thường"]
    LU --> SB["Second Brain WebView"]
    SB --> A{"Native authorization"}
    A -->|Từ chối| Deny["Dừng yêu cầu"]
    A -->|Được cấp quyền| Host["Rust host theo project"]
    Host --> DB[("SQLCipher")]
    Key["DPAPI CurrentUser"] --> DB
    Host --> R["Retrieval và kiểm tra nguồn"]
    R --> IPC["AF_UNIX và kiểm tra PID"]
    IPC --> W["Worker AppContainer<br/>Qwen trên CPU"]
    W -->|Kết quả cục bộ| Host
```

Không có đường chuyển tự động từ worker bảo vệ sang provider remote hay công cụ của chat thường. Đây là thiết kế của luồng xử lý. Xem [giới hạn bằng chứng](SECURITY.md) để biết các kiểm tra còn thiếu.

<a id="retrieval"></a>
## Từ truy vấn đến nguồn

Trong [protected_preview](src-tauri/memory-pilot/src/library/retrieve.rs), ứng dụng kiểm tra quyền đọc và kho mã hóa trước khi truy vấn. Nó tách tối đa tám từ gồm chữ hoặc số rồi ghép bằng AND cho FTS. Nếu tìm không ra, hãy thử vài từ khóa đặc trưng thay cho cả câu hỏi.

| Nguồn | Điều kiện chọn trong luồng xem trước |
|---|---|
| Memory | Tối đa ba mục xếp theo BM25, trạng thái verified, không gắn cờ nhạy cảm và có nguồn người dùng đúng revision |
| Knowledge Graph | Tối đa hai nút khớp tên hoặc bí danh đã duyệt. Mỗi nút xét tối đa hai cạnh đã duyệt có đoạn tài liệu làm căn cứ. |
| Tài liệu | FTS5 chọn tối đa 12 ứng viên theo BM25 trong project. Bỏ tài liệu lưu trữ và đoạn thuộc revision cũ. |

Các ứng viên dùng chung giới hạn **6 nguồn và 4.096 byte JSON**. Mỗi đoạn trích lấy tối đa 240 ký tự. Với tài liệu và quan hệ, ứng dụng kiểm tra SHA-256 trên nội dung đoạn gốc trước khi trích. Lịch sử có ngân sách riêng, tối đa **4 lượt và 4.096 byte JSON**. Khi thiếu chỗ, nội dung có thể bị rút ngắn. Xem [protected_chat.rs](src-tauri/memory-pilot/src/protected_chat.rs).

## Một lượt Protected Local Chat

```mermaid
sequenceDiagram
    actor User as Người dùng
    participant UI as Second Brain
    participant Host as Rust host
    participant DB as Kho project
    participant Worker as Qwen worker
    User->>UI: Nhập từ khóa và câu hỏi
    UI->>Host: Gửi yêu cầu theo quyền đã cấp
    Host->>Host: Kiểm tra caller, quyền và bộ lọc mạng
    Host->>DB: Đọc nguồn và lịch sử hợp lệ
    DB-->>Host: Trích đoạn, revision và lượt gần nhất
    Host->>Worker: Gửi ngữ cảnh qua IPC đã xác minh
    Worker-->>Host: Trả kết quả
    alt Còn quyền và nguồn không đổi
        Host->>DB: Ghi lượt và nguồn cùng conversation ID
        Host-->>UI: Trả câu trả lời và trích dẫn
    else Stop, thu hồi quyền hoặc nguồn thay đổi
        Host-->>UI: Hủy lượt và không công bố kết quả
    end
```

[Bộ điều phối](src-tauri/memory-pilot/src/native_candidate.rs) kiểm tra lượt cha khi tiếp tục cuộc trò chuyện. [Worker](src-tauri/memory-pilot/src/production_runtime/inference.rs) nhận tài liệu và lịch sử dưới dạng tham khảo không đáng tin cậy. Cấu hình hiện tại dùng context 4.096 token, giới hạn sinh 160 token, CPU và 0 GPU layer. Các con số token này khác với ngân sách byte của phần trích nguồn.

<a id="native"></a>
## Đầu vào cho bản Windows

- [Cargo.toml](src-tauri/Cargo.toml) khai báo feature `second-brain-production`. Tên feature không phải chứng nhận sẵn sàng cho production.
- [build.rs](src-tauri/memory-pilot/build.rs) yêu cầu MSVC, SQLCipher 4.20.0 có namespace riêng và OpenSSL 3.5.10. Các biến `LU_SQLCIPHER_LIB_DIR` và `LU_OPENSSL_LIB_DIR` phải trỏ đúng thư mục đã xác minh bên dưới `phase-8b-profile/dependencies` ở workspace cha. Bản clone không chứa những thư viện này.
- [Danh sách hash runtime](src-tauri/memory-pilot/src/production_runtime/llama-windows.sha256) và mã inference ghim runtime cùng `qwen2.5-coder-7b-instruct-q4_k_m.gguf`. Worker cần vùng staging riêng, khoảng 4,36 GiB cho bản model này. Không thay đổi quyền của GGUF gốc.
- Repo giữ mã nguồn, lockfile, tài liệu và fixture kiểm thử của dự án. Model suy luận, bản cài, DLL đã biên dịch, cache, bằng chứng riêng của máy và dữ liệu sử dụng nằm ngoài repo. Tệp GGUF nhỏ trong `src-tauri/fixtures/cvec/` là vector kiểm thử từ upstream.

Tài liệu và workflow upstream được giữ để đối chiếu mã. GitHub Actions đã được tắt khi tạo kho này. Không dùng quy trình phát hành upstream để thay thế gói cá nhân đang cài.
