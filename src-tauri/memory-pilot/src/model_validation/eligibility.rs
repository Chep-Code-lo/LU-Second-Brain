//! Evidence eligibility operates only on already authorized sources.
use std::collections::BTreeSet;

fn fold(c:char)->char {
    match c {
        'á'|'à'|'ả'|'ã'|'ạ'|'ă'|'ắ'|'ằ'|'ẳ'|'ẵ'|'ặ'|'â'|'ấ'|'ầ'|'ẩ'|'ẫ'|'ậ'=>'a',
        'é'|'è'|'ẻ'|'ẽ'|'ẹ'|'ê'|'ế'|'ề'|'ể'|'ễ'|'ệ'=>'e',
        'í'|'ì'|'ỉ'|'ĩ'|'ị'=>'i','ó'|'ò'|'ỏ'|'õ'|'ọ'|'ô'|'ố'|'ồ'|'ổ'|'ỗ'|'ộ'|'ơ'|'ớ'|'ờ'|'ở'|'ỡ'|'ợ'=>'o',
        'ú'|'ù'|'ủ'|'ũ'|'ụ'|'ư'|'ứ'|'ừ'|'ử'|'ữ'|'ự'=>'u','ý'|'ỳ'|'ỷ'|'ỹ'|'ỵ'=>'y','đ'=>'d',x=>x,
    }
}
pub(super) fn normalized(s:&str)->String {
    s.to_lowercase().chars().filter(|c|!('\u{0300}'..='\u{036f}').contains(c)).map(fold)
        .map(|c|if c.is_alphanumeric(){c}else{' '}).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}
fn words(s:&str)->BTreeSet<&str>{
    const STOP:&str="a an the of in or is are what which how who for and has have does do did can should to at it as per this that find give using specification cho biet cua la gi bao nhieu nao duoc cua voi o tai hoi ve nay quy dinh nhu the tim minh may mot cho va theo";
    s.split_whitespace().filter(|w| !STOP.split_whitespace().any(|s|s==*w)).collect()
}
pub(super) fn ambiguous(q:&str)->bool{
    let query=format!(" {} ",normalized(q));
    [" or "," hay "," hoac "].iter().any(|s|query.contains(s))
}
pub(super) fn eligible(query:&str,body:&str,similarity:f32,runner_up:f32)->bool {
    let q=normalized(query);let b=normalized(body);
    if ambiguous(query)||q.is_empty()||b.is_empty(){return false}
    let neg=|s:&str|s.split_whitespace().any(|w|matches!(w,"not"|"never"|"without"|"khong"));
    if neg(&q)&&!neg(&b){return false}
    let terms=words(&q);let text=words(&b);
    if terms.is_empty(){return false}
    let requires_id=|w:&&str|w.chars().any(|c|c.is_ascii_digit())&&w.chars().any(|c|c.is_alphabetic());
    if terms.iter().filter(|w|requires_id(w)).any(|id|!text.contains(id)){return false}
    // Preserve multiword named entities. A shared first word cannot authorize a different branch.
    let mut name=Vec::new();
    for word in query.split_whitespace().chain(std::iter::once("")) {
        let token=word.trim_matches(|c:char|!c.is_alphanumeric());
        if !token.is_empty() && token.chars().next().is_some_and(char::is_uppercase) {
            name.push(normalized(token));
        } else {
            if name.len()>1 && !b.contains(&name.join(" ")){return false}
            name.clear();
        }
    }
    // Closed bilingual property vocabulary. These signals require the subject as well.
    const FIELDS:&[&[&str]]=&[
        &["temperature","how hot","heat setting","nhiet do","nong den","degrees","°c"],
        &["format","encoding","serialization","dinh dang","kieu tep","kieu gi"],
        &["distance","how far","quang duong","bao xa","chieu dai tuyen"],
        &["voltage","potential","dien ap","hieu dien the","bao nhieu von"],
        &["location","where","whereabouts","dia diem","vi tri","o dau","gap nhau o"],
        &["color","colour","hue","mau","sac mau"],
        &["number of","how many","so lan","bao nhieu lan","may lan","retry"],
        &["weight","load","weigh","kg","tai trong","bao nhieu can"],
        &["time","hour","gio","luc may"],&["width","how wide","chieu rong","rong bao nhieu"],
        &["who","whose","sponsor","do ai","nha tai tro","custodian"],
    ];
    let flags=|s:&str|->Vec<usize>{let padded=format!(" {s} ");FIELDS.iter().enumerate()
        .filter(|(_,aliases)|aliases.iter().any(|a|padded.contains(&format!(" {a} ")))).map(|(i,_)|i).collect()};
    let wanted=flags(&q);let provided=flags(&b);
    if !wanted.is_empty() && !wanted.iter().all(|a|provided.contains(a)){return false}
    let subject=body.split_whitespace().next().map(normalized).unwrap_or_default();
    let subject_match=!subject.is_empty() && terms.contains(subject.as_str());
    if !wanted.is_empty() && (subject_match || terms.iter().filter(|w|requires_id(w)).any(|w|text.contains(w))){return true}
    let common=terms.intersection(&text).count();
    let coverage=common as f32 / terms.len() as f32;
    // Accent folding is a candidate signal only. Preserve polarity and proximity.
    let margin=similarity-runner_up;
    common>=2 && coverage>=0.66 || common>=1 && similarity>=0.87 && margin>=0.035 && coverage>=0.25
}


pub(super) fn accent_score(query:&str,body:&str)->usize{
    if !query.is_ascii() || body.is_ascii(){return 0}
    let (q,b)=(normalized(query),normalized(body));
    let count=words(&q).intersection(&words(&b)).count();
    if count<2{0}else{count}
}
