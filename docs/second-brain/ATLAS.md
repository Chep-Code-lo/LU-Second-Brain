# Atlas · Từ tệp văn bản đến câu trả lời có nguồn

[README](../../README.md) · [Tệp atlas.txt](atlas.txt) · [Cơ chế truy xuất](../../ARCHITECTURE.md#retrieval)

Bạn sẽ dùng một tài liệu tổng hợp để kiểm tra ba điều. Ứng dụng tìm thấy đoạn nào, đồ thị lưu quan hệ theo chiều nào và câu trả lời có bám vào nguồn hay không. Đây là hướng dẫn với kết quả mong đợi. Bạn cần bản Windows có Second Brain đã được cấp quyền.

## 1. Đọc dữ liệu trước khi nhập

Mở [atlas.txt](atlas.txt) trên GitHub, chọn **Download raw file** và giữ nguyên tệp UTF-8. Tệp mẫu khai báo hai thực thể và một quan hệ.

| Bản tải trực tiếp từ GitHub | Giá trị để đối chiếu |
|---|---|
| Kích thước | 243 byte |
| SHA-256 | `8c8c072269ce7a19d4b4efdc239b923376990b3e28079b8878a6d5eacc61713e` |

Nếu trình soạn thảo đổi kiểu xuống dòng, hash có thể thay đổi. Tải lại bản gốc trước khi đối chiếu. Hash trên áp dụng cho toàn bộ tệp, còn hash đi kèm trích dẫn áp dụng cho đoạn nguồn.

```text
entity | project | Atlas | dự án minh họa | AtlasDemo
entity | technology | Prism | bộ dựng bản nháp | PrismEngine
edge | Atlas | DEPENDS_ON | Prism
```

Mỗi dòng `entity` gồm loại, tên, mô tả và bí danh. Dòng `edge` ghi nút đầu, tên quan hệ và nút cuối. Giữ một dấu cách mỗi bên ký tự `|`. Nút đầu là thành phần phụ thuộc.

```mermaid
flowchart LR
    A["Atlas · project"] -->|DEPENDS_ON| P["Prism · technology"]
    D["atlas.txt · đoạn nguồn"] -.-> A
    D -.-> P
```

## 2. Nhập vào đúng project

1. Trong **Second Brain**, kiểm tra project thử nghiệm và mở khóa bằng phê duyệt native.
2. Trong **Native Document Library**, chọn **Select synthetic text with native picker** và mở `atlas.txt`.
3. Đối chiếu tên, kích thước và SHA-256, rồi chọn **Confirm native document import**. Nếu quá 120 giây, hãy chọn lại tệp để nhận biên nhận mới.
4. Mở tài liệu. Tìm `Atlas` bằng **Search native documents** và kiểm tra đoạn gốc. Ghi lại revision nếu cần đối chiếu sau này.

Bộ chọn tệp của luồng này hỗ trợ `.txt` và `.md`, tối đa 128 KiB mỗi tệp. Luồng nhập này từ chối PDF và DOCX khi chưa có bộ phân tích được cách ly phù hợp.

## 3. Duyệt từng nguồn và quan hệ

Trong tài liệu, chọn **Confirm source occurrence** cho cả Atlas và Prism sau khi đọc đoạn gốc. Chọn **Propose source-backed relationships**. Trong **Native Knowledge Graph**, tìm `Atlas` bằng **Search native graph**, mở nút và kiểm tra cạnh đang chờ duyệt. Chỉ chọn **Confirm relationship** nếu hướng đi là `Atlas → DEPENDS_ON → Prism`.

Dùng **Traverse reviewed relationships** để xem cạnh vừa duyệt. Việc xác nhận rằng tài liệu có một câu không đồng nghĩa thông tin ngoài đời chắc chắn đúng.

## 4. Hỏi và đối chiếu

Nhập **Atlas** vào ô tìm nguồn rồi chọn **Preview memory, document and graph sources**. Thao tác xem trước chưa gửi đoạn trích cho model. Nếu đã làm [ví dụ memory](../../README.md#quickstart), có thể thấy thêm ghi chú về màu bản nháp.

| Câu hỏi trong Protected Local Chat | Điều cần kiểm tra |
|---|---|
| Atlas phụ thuộc vào thành phần nào? | Câu trả lời mong đợi là Prism. Mở trích đoạn có dòng `edge` để kiểm tra. |
| Tài liệu có nói Prism phụ thuộc vào Atlas không? | Không có căn cứ cho chiều ngược lại trong tệp này. |
| Ai là người duyệt ngân sách Atlas? | Tệp mẫu không chứa thông tin này. Khi chỉ dùng dữ liệu mẫu, một cái tên cụ thể là dấu hiệu cần kiểm tra lại. |

Với mỗi câu, chọn **Ask local model**. Dùng **New conversation** trước khi thử câu độc lập nếu muốn tránh ảnh hưởng của lượt trước. Kiểm tra nguồn của chính lượt trả lời vì chúng được truy xuất lại khi hỏi.

## 5. Nếu kết quả không như mong đợi

| Hiện tượng | Kiểm tra đầu tiên |
|---|---|
| Không có đoạn trích | Đúng project, đúng revision và từ khóa ngắn `Atlas`. Các từ trong truy vấn FTS được kết hợp bằng AND. |
| Có tài liệu nhưng thiếu cạnh | Đã duyệt cả hai thực thể, đề xuất cạnh và duyệt đúng chiều chưa? |
| Có cạnh nhưng thiếu memory | Memory cần được xác nhận, đủ điều kiện truy xuất và nằm trong ngân sách ngữ cảnh. |
| Muốn lưu câu trả lời | Chọn **Send this answer to memory review** rồi đọc, sửa hoặc từ chối trước khi xác nhận. |

Kết thúc bằng **Lock Second Brain**. Không nhập dữ liệu thật để xử lý lỗi của ví dụ.

### Đối chiếu với mã nguồn

[Bộ chọn tệp](../../src-tauri/memory-pilot/src/library/selection.rs) · [Định dạng đồ thị](../../src-tauri/memory-pilot/src/library/graph.rs) · [Truy xuất](../../src-tauri/memory-pilot/src/library/retrieve.rs) · [Giao diện](../../src/components/second-brain/SecondBrainLibrary.tsx)
