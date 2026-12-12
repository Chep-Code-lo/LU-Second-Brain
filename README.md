![Unified LU Second Brain — Hỏi trên máy. Kiểm tra tận nguồn.](docs/second-brain/unified-lu.png)

<p align="center">
  <a href="#quickstart"><strong>Dùng thử</strong></a>　 · 　
  <a href="docs/second-brain/ATLAS.md"><strong>Ví dụ Atlas</strong></a>　 · 　
  <a href="#rag"><strong>Sơ đồ RAG</strong></a>　 · 　
  <a href="ARCHITECTURE.md"><strong>Kiến trúc</strong></a>　 · 　
  <a href="SECURITY.md"><strong>Bảo mật</strong></a>
</p>

# Unified LU · Second Brain

Một tháng sau khi quay lại dự án, bạn còn nhớ nhóm đã chọn công cụ nào và quyết định đó nằm ở đâu không? **Second Brain** tìm lại ghi chú đã duyệt, đoạn tài liệu và quan hệ giữa các khái niệm. Bạn có thể đọc nguồn trước, hỏi Qwen ngay trên máy rồi chọn điều đáng ghi nhớ cho lần sau.

Đây là bản tùy biến của [Locally Uncensored](https://github.com/PurpleDoubleD/locally-uncensored) trên Windows x64. Chat thông thường, Agent và Coding vẫn nằm trong cùng ứng dụng.

> [!WARNING]
> Bản cá nhân đang được dùng thử với dữ liệu không nhạy cảm. **Production và dữ liệu nhạy cảm đều chưa sẵn sàng.** Repo này chứa mã nguồn. Không có bộ cài, profile, lịch sử chat hoặc trọng số Qwen. Xem [giới hạn bảo mật](SECURITY.md) trước khi dùng.

## Một câu hỏi, ba loại nguồn

![Ví dụ giả lập với dự án Atlas. Memory cho biết màu bản nháp, tài liệu mô tả Prism, còn cạnh DEPENDS_ON xác nhận chiều phụ thuộc từ Atlas tới Prism.](docs/second-brain/atlas-rag.png)

Ví dụ trên minh họa cách đọc kết quả. Cả ba nguồn đều nhắc đến Atlas, nhưng **chỉ quan hệ có hướng** trả lời trực tiếp câu hỏi về phụ thuộc. Hãy mở đoạn gốc trước khi chấp nhận câu trả lời.

**[Thử với tệp atlas.txt](docs/second-brain/ATLAS.md)** · [Xem dữ liệu mẫu](docs/second-brain/atlas.txt) · [Cách duyệt memory](#memory) · [Đọc mã nguồn](#source)

<a id="quickstart"></a>
## Dùng thử

Ví dụ này dành cho bản Windows đã tích hợp đầy đủ Second Brain. Dùng dữ liệu giả để dễ đối chiếu kết quả.

1. Mở **Chat → Second Brain → Open Second Brain**. Kiểm tra phạm vi trong hộp thoại Windows, chọn **Check native availability** rồi **Unlock with native approval**.
2. Trong project thử nghiệm, chọn **New memory**. Đặt tiêu đề `Màu bản nháp`, nhập `Atlas dùng màu hổ phách cho bản nháp.` rồi chọn **Save to Second Brain**. Mở lại mục đang chờ, đọc nội dung và chọn **Confirm reviewed memory**.
3. Nhập `Atlas` vào ô tìm nguồn. Chọn **Preview memory, document and graph sources**. Kiểm tra đoạn trích và revision của nguồn vừa duyệt.
4. Trong **Protected Local Chat**, hỏi *“Bản nháp Atlas dùng mã màu nào?”* rồi chọn **Ask local model**. Đáp án mong đợi là *HỔ PHÁCH*. So sánh câu trả lời với đoạn trích.
5. Chọn **Show saved conversations** để mở lại cuộc hội thoại. Khi xong, dùng **Lock Second Brain**. Nếu cần hủy lượt đang chạy, chọn **Stop inference and lock workspace**. Thao tác này cũng khóa workspace.

Nếu không có nguồn phù hợp, kiểm tra project, trạng thái duyệt và từ khóa trước khi hỏi lại. Ô tìm nguồn và câu hỏi cho model là hai trường riêng.

## Chọn đúng chế độ

| | Ordinary Chat | Protected Local Chat |
|---|---|---|
| Model | Provider local hoặc remote theo cấu hình | Qwen2.5 Coder 7B Instruct Q4_K_M đã ghim hash |
| Ngữ cảnh | Lịch sử và dữ liệu bạn chọn trong chat thường | Nguồn đủ điều kiện và lịch sử giới hạn trong project được cấp quyền |
| Công cụ | Agent, Coding, MCP theo quyền hiện có | Không cấp công cụ, shell hay MCP cho worker |
| Lưu trữ | Kho chat thông thường | Lượt hoàn tất và nguồn đi kèm trong kho mã hóa riêng |

<a id="rag"></a>
## RAG hoạt động thế nào?

RAG là cách lấy thông tin liên quan trước khi model viết câu trả lời. Ở đây, từ khóa **Atlas** chọn nguồn. Câu hỏi **“Bản nháp dùng màu nào?”** cho model biết cần làm gì với các nguồn đó.

| Truy xuất | Giới hạn của lượt hỏi |
|---|---|
| Tìm theo từ khóa | FTS5 và BM25, tối đa 8 từ kết hợp bằng AND |
| Nguồn chuyển cho model | Tối đa 6 nguồn trong 4.096 byte JSON |
| Lịch sử gần nhất | Tối đa 4 lượt trong ngân sách 4.096 byte riêng |
| Model cục bộ | Qwen2.5 Coder 7B, CPU, cửa sổ 4.096 token |

<details>
<summary><strong>Xem sơ đồ đầy đủ từ lúc kiểm tra quyền đến lúc ghi hội thoại</strong></summary>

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

</details>

**Cách đọc kết quả.** Memory có ID và revision. Tài liệu có thêm mã đoạn, vị trí và SHA-256. Quan hệ trong đồ thị dẫn về đoạn tài liệu làm căn cứ. Hash giúp kiểm tra đoạn nguồn có thay đổi hay không. Bạn vẫn cần đối chiếu xem nguồn có thực sự ủng hộ câu trả lời hay không.

Đường truy xuất này dùng tìm kiếm từ khóa và quan hệ đã duyệt. Không cần tải embedding model để chạy luồng trên. [Xem truy vấn và giới hạn cụ thể](ARCHITECTURE.md#retrieval).

<a id="memory"></a>
## Vòng đời memory

Một câu trả lời đã lưu trong lịch sử chưa phải là kiến thức được duyệt. Chọn **Send this answer to memory review** dưới câu trả lời, sau đó **Refresh memories** để xem lại đề xuất. Khi sửa nội dung, dùng **Save edit as pending** rồi duyệt lại phiên bản mới.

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

| Tác vụ trong mục Task | Khi nào nên dùng |
|---|---|
| **Project summary** | Quay lại dự án và cần phân biệt điều đã biết với điều còn chưa chắc chắn |
| **Suggest duplicate merges** | Hai ghi chú có vẻ cùng nói về một quyết định và cần so nguồn trước khi gộp |
| **Suggest memory updates** | Một tài liệu mới có thể khiến ghi chú cũ lỗi thời |

Khi tổng hợp theo yêu cầu mà không nhập từ khóa, ứng dụng xét tối đa sáu memory đủ điều kiện được cập nhật gần đây. Đề xuất chỉ được xác nhận qua thao tác của người dùng. Không lưu mật khẩu, token hoặc khóa riêng trong memory.

## Câu hỏi thường gặp

<details>
<summary><strong>Vì sao có tài liệu nhưng không thấy quan hệ trong đồ thị?</strong></summary>

Nhập tệp, duyệt các thực thể và duyệt quan hệ là ba thao tác riêng. Dòng mô tả quan hệ cần đúng định dạng. [Ví dụ Atlas](docs/second-brain/ATLAS.md) chỉ rõ từng bước và cách kiểm tra chiều của cạnh.

</details>

<details>
<summary><strong>Đổi project xong thì workspace bị khóa. Có mất dữ liệu không?</strong></summary>

Tạo và chuyển project đều kết thúc ở trạng thái khóa. Kiểm tra tên project và mở khóa lại bằng phê duyệt native. Không dùng thao tác xóa để xử lý lỗi chuyển project. Xóa project sẽ thu hồi quyền truy cập cả các snapshot cũ của project đó.

</details>

<details>
<summary><strong>Vì sao Qwen bị chặn trong khi ordinary chat vẫn hoạt động?</strong></summary>

Hai chế độ có yêu cầu khác nhau. Kiểm tra thông báo native, quyền đang cấp, model đã ghim hash, bộ lọc mạng Windows và dung lượng staging. Nếu hệ thống không xác minh được điều kiện chạy, giữ nguyên bảo vệ và dừng. Không chuyển tài liệu sang provider remote để thử lại.

</details>

<details>
<summary><strong>Clone repo có chạy được ngay như bản desktop đã cài không?</strong></summary>

Bản clone chứa mã nguồn và fixture. Cần thêm runtime, model và các thư viện native có đúng danh tính. Xem [đầu vào Windows](ARCHITECTURE.md#native) trước khi chuẩn bị môi trường.

</details>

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
