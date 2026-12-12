# Unified LU · Second Brain

**Hỏi lại những gì bạn đã lưu, xem nguồn trước khi hỏi và quyết định điều gì AI được ghi nhớ.**

Đây là phiên bản tùy biến của [Locally Uncensored](https://github.com/PurpleDoubleD/locally-uncensored), tích hợp Second Brain vào ứng dụng desktop trên Windows. Bạn có thể dùng chat và công cụ hiện có, sau đó mở một project riêng để tra cứu tài liệu, memory và Knowledge Graph bằng Qwen chạy trên máy.

**Windows x64** · **Tauri + Rust** · **React + TypeScript** · **SQLCipher** · **Qwen2.5 Coder 7B**

> [!WARNING]
> Bản cá nhân đang được dùng thử với dữ liệu không nhạy cảm. **Production và dữ liệu nhạy cảm đều chưa sẵn sàng.** Repo này chứa mã nguồn. Không có bộ cài, profile, lịch sử chat hoặc trọng số Qwen. Xem [giới hạn bảo mật](SECURITY.md) trước khi dùng.

[Dùng thử](#quickstart) · [Sơ đồ RAG](#rag) · [Vòng đời memory](#memory) · [Kiến trúc](ARCHITECTURE.md) · [Mã nguồn](#source)

<a id="quickstart"></a>
## Dùng thử

Ví dụ này dành cho bản Windows đã tích hợp đầy đủ Second Brain. Dùng dữ liệu giả để dễ đối chiếu kết quả.

1. Mở **Chat → Second Brain → Open Second Brain**. Kiểm tra phạm vi trong hộp thoại Windows, chọn **Check native availability** rồi **Unlock with native approval**.
2. Trong project thử nghiệm, tạo memory với nội dung `Atlas dùng mã màu HỔ PHÁCH cho bản nháp.` Đọc lại và chọn **Confirm reviewed memory**.
3. Nhập `Atlas` vào ô tìm nguồn. Chọn **Preview memory, document and graph sources**. Kiểm tra đoạn trích và revision của nguồn vừa duyệt.
4. Trong **Protected Local Chat**, hỏi *“Bản nháp Atlas dùng mã màu nào?”* rồi chọn **Ask local model**. Đáp án mong đợi là *HỔ PHÁCH*. So sánh câu trả lời với đoạn trích.
5. Chọn **Show saved conversations** để mở lại cuộc hội thoại. Khi xong, dùng **Lock Second Brain**. Chọn **Stop** nếu cần hủy một lượt đang chạy.

Nếu không có nguồn phù hợp, kiểm tra project, trạng thái duyệt và từ khóa trước khi hỏi lại. Ô tìm nguồn và câu hỏi cho model là hai trường riêng.

| | Ordinary Chat | Protected Local Chat |
|---|---|---|
| Model | Provider local hoặc remote theo cấu hình | Qwen2.5 Coder 7B Instruct Q4_K_M đã ghim hash |
| Ngữ cảnh | Lịch sử và dữ liệu bạn chọn trong chat thường | Nguồn đủ điều kiện và lịch sử giới hạn trong project được cấp quyền |
| Công cụ | Agent, Coding, MCP theo quyền hiện có | Không cấp công cụ, shell hay MCP cho worker |
| Lưu trữ | Kho chat thông thường | Lượt hoàn tất và nguồn đi kèm trong kho mã hóa riêng |

<a id="rag"></a>
## RAG hoạt động thế nào?

RAG là cách lấy thông tin liên quan trước khi model viết câu trả lời. Ở đây, từ khóa **Atlas** chọn nguồn. Câu hỏi **“Bản nháp dùng màu nào?”** cho model biết cần làm gì với các nguồn đó.

```mermaid
flowchart TD
    Q["Từ khóa tìm nguồn"] --> A{"Quyền đọc và project hợp lệ?"}
    A -->|Không| X["Dừng và từ chối truy cập"]
    A -->|Có| R["Truy xuất trong project"]
    R --> M["Memory đã duyệt<br/>FTS5 và BM25"]
    R --> G["Knowledge Graph<br/>Quan hệ đã duyệt có nguồn"]
    R --> D["Document Library<br/>Đoạn văn thuộc revision hiện tại"]
    G --> V["Đối chiếu đoạn gốc và SHA-256"]
    D --> V
    V --> B["Kiểm tra nguồn và giới hạn ngữ cảnh"]
    M --> B
    B --> P["Xem trước nguồn"]
    B --> C["Ngữ cảnh cho lượt hỏi"]
    H["Tối đa 4 lượt gần nhất"] --> C
    U["Câu hỏi của người dùng"] --> C
    C --> W["Qwen chạy cục bộ trong AppContainer"]
    W --> K{"Quyền và nguồn còn hợp lệ?"}
    K -->|Có| S["Lưu câu hỏi, câu trả lời và nguồn đã dùng"]
    K -->|Hủy hoặc thu hồi| F["Không lưu lượt bị hủy"]
```

**Cách đọc kết quả.** Memory có ID và revision. Tài liệu có thêm mã đoạn, vị trí và SHA-256. Quan hệ trong đồ thị dẫn về đoạn tài liệu làm căn cứ. Hash giúp kiểm tra đoạn nguồn có thay đổi hay không. Bạn vẫn cần đối chiếu xem nguồn có thực sự ủng hộ câu trả lời hay không.

Đường truy xuất này dùng tìm kiếm từ khóa và quan hệ đã duyệt. Không cần tải embedding model để chạy luồng trên. [Xem truy vấn và giới hạn cụ thể](ARCHITECTURE.md#retrieval).

<a id="memory"></a>
## Vòng đời memory

Lưu lịch sử hội thoại và chấp nhận kiến thức dài hạn là hai thao tác riêng. Bạn có thể yêu cầu model tìm nội dung trùng, đề xuất cập nhật hoặc tóm tắt project. Đề xuất cần người dùng xem lại.

```mermaid
flowchart LR
    A["Ghi chú hoặc đề xuất từ AI"] --> P["Chờ duyệt"]
    P -->|Edit| E["Sửa nội dung"]
    E --> P
    P -->|Confirm| V["Đã xác nhận"]
    P -->|Reject| R["Loại đề xuất"]
    V --> S["Có thể dùng khi truy xuất"]
    V -->|Forget| F["Thu hồi nguồn và xử lý nội dung phụ thuộc"]
```

Khi tổng hợp theo yêu cầu mà không nhập từ khóa, ứng dụng xét tối đa sáu memory đủ điều kiện được cập nhật gần đây. Không tự động xác nhận đề xuất. Không lưu mật khẩu, token hoặc khóa riêng trong memory.

<a id="source"></a>
## Đọc và bảo trì mã nguồn

| Muốn tìm hiểu | Điểm bắt đầu |
|---|---|
| Giao diện, duyệt memory và chat | [SecondBrainWorkspace](src/components/second-brain/SecondBrainWorkspace.tsx) · [SecondBrainLibrary](src/components/second-brain/SecondBrainLibrary.tsx) |
| Gọi lệnh native | [Client TypeScript](src/lib/second-brain-client.ts) · [Điều phối Rust](src-tauri/memory-pilot/src/native_candidate.rs) |
| Truy xuất và trích nguồn | [Retrieval](src-tauri/memory-pilot/src/library/retrieve.rs) · [Graph](src-tauri/memory-pilot/src/library/graph.rs) |
| Worker và lịch sử được bảo vệ | [Inference](src-tauri/memory-pilot/src/production_runtime/inference.rs) · [Transcript](src-tauri/memory-pilot/src/protected_chat.rs) |
| Quyền, dữ liệu và khôi phục | [Kiến trúc](ARCHITECTURE.md) · [Bảo mật](SECURITY.md) |

### Chuẩn bị frontend

Với Git và Node.js 22, có thể cài dependency theo lockfile và kiểm tra TypeScript từ thư mục gốc của repo.

```powershell
git clone https://github.com/Chep-Code-lo/LU-Second-Brain.git
cd LU-Second-Brain
npm ci
npm run typecheck
```

Lệnh trên chỉ chuẩn bị và kiểm tra frontend. Bản Windows đầy đủ cần Rust, MSVC, WebView2, thư viện mã hóa và runtime đã xác minh. [Các đầu vào native](ARCHITECTURE.md#native) giải thích vì sao chỉ clone repo chưa đủ để tạo lại MSI. Không chạy bản phát triển trên profile đang dùng.

### Nguồn gốc và giấy phép

Phát triển từ **Locally Uncensored 3.1.3** của [PurpleDoubleD và các cộng tác viên](https://github.com/PurpleDoubleD/locally-uncensored). Các thay đổi tại đây tập trung vào Second Brain, lưu trữ mã hóa, RAG theo project và suy luận cục bộ. Đây là bản tùy biến độc lập. Xem [README gốc](UPSTREAM-README.md), [thành phần bên thứ ba](third-party/) và [GNU AGPL-3.0-only](LICENSE).
