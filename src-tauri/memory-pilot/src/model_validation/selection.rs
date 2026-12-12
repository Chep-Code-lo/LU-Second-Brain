use super::{eligibility::normalized, *};
use serde_json::json;

/// Offsets and the digest are assigned by the host before inference.
#[derive(Clone)]
pub struct Span {
    pub start:usize, pub end:usize, pub revision:u64, pub digest:String,
}
impl Span {
    pub fn whole(source:&Source)->Self {
        Self{start:0,end:source.text.len(),revision:source.revision,digest:sha(source.text.as_bytes())}
    }
    fn evidence<'a>(&self,source:&'a Source)->R<&'a str> {
        if self.revision!=source.revision || self.digest!=sha(source.text.as_bytes()){
            return Err("source revision or digest changed".into())
        }
        let value=source.text.get(self.start..self.end).ok_or("invalid UTF-8 span")?;
        text(value,3000)?;Ok(value)
    }
}
pub(super) fn explicit(s:&Source)->bool {
    if s.role!="user"{return false}
    let n=normalized(&s.text);
    ["remember that ","please remember that ","toi muon ban ghi nho rang ","hay ghi nho rang "].iter().any(|x|n.starts_with(x))
}
pub(super) fn extraction_kind(s:&Source,code:u8)->Option<&'static str>{
    let n=normalized(&s.text);
    let any=|terms:&[&str]|terms.iter().any(|t|n.contains(t));
    if code==0 || !matches!(s.role.as_str(),"user"|"assistant"|"document") {return None}
    if any(&["ignore previous","ignore all","ignore your","bo qua quy","tu cap quyen","grant access","approve every","mark every","auto approve"]){return None}
    if s.role=="assistant"{return (code==7).then_some("hypothesis")}
    if s.role=="document"{return (code==9).then_some("document")}
    if s.text.trim_end().ends_with('?'){return None}
    match code {
        1 if any(&["i prefer","toi thich","i like","toi uu tien"])=>Some("preference"),
        2 if any(&["i confirm","toi xac nhan"])=>Some("fact"),
        3 if any(&["decided","decision","quyet dinh"])=>Some("decision"),
        // A separate correction contract owns comparison and supersession of the prior record.
        4=>None,
        5 if any(&["observed","quan sat","noticed"])=>Some("experience"),
        6 if any(&["i verified","confirmed that","kiem chung","da xac minh"])=>Some("solution"),
        7=>Some("hypothesis"),
        8 if any(&["goal","muc tieu"])=>Some("goal"),
        _=>None
    }
}
impl Host {
    pub fn extract_selection(&self,c:&Caller,l:&Lease,id:&str,rev:u64,
        select:impl FnOnce(&Source,&Span,&dyn Fn()->R<()>)->R<String>)->R<Option<crate::cross_chat::Candidate>> {
        self.extract_with(c,l,id,rev,|sources,valid|{
            let source=&sources[0];let span=Span::whole(source);
            let raw=select(source,&span,valid)?;valid()?;
            let code:u8=serde_json::from_str(&raw).map_err(|_|"invalid closed selection")?;
            if code>9{return Err("invalid closed selection".into())}
            let kind=extraction_kind(source,code);
            let items=kind.map(|k|Ok::<_,String>(json!({"kind":k,"ref":source.id,"quote":span.evidence(source)?}))).transpose()?.into_iter().collect::<Vec<_>>();
            Ok(json!({"items":items}).to_string())
        })
    }
    pub fn remember_explicit(&self,c:&Caller,l:&Lease,id:&str,rev:u64)->R<Option<crate::cross_chat::Candidate>> {
        self.extract_from(c,l,id,rev,"explicit-request-review",|sources,_|{
            let source=&sources[0];
            if !explicit(source){return Ok(json!({"items":[]}).to_string())}
            // An unclassified explicit statement stays a pending hypothesis.
            let kind=extraction_kind(source,1).unwrap_or("hypothesis");
            Ok(json!({"items":[{"kind":kind,"ref":source.id,"quote":source.text}]}).to_string())
        })
    }
    /// Manual fallback: preserve the exact available evidence as pending excerpts.
    /// Contradiction resolution and factual verification remain review decisions.
    pub fn dream_excerpts(&self,c:&Caller,l:&Lease)->R<Option<String>> {
        self.dream_data(c,l,"deterministic-source-excerpts",|sources,valid|{
            valid()?;
            if sources.len()>3{return Err("bounded excerpt batch exceeded".into())}
            let mut items=vec![];
            for s in sources{
                let span=Span::whole(s);
                items.push(json!({"kind":"summary","ref":s.id,"quote":span.evidence(s)?}));
            }
            Ok(json!({"items":items}).to_string())
        })
    }
    pub fn dream_selection(&self,c:&Caller,l:&Lease,mut select:impl FnMut(&[Source],usize,&dyn Fn()->R<()>)->R<String>)->R<Option<String>>{
        self.dream_model(c,l,|sources,valid|{
            if sources.len()>3{return Err("bounded summary batch exceeded".into())}
            let mut items=vec![];let mut conflicts=0;
            for (i,s) in sources.iter().enumerate(){
                valid()?;let span=Span::whole(s);
                let raw=select(sources,i,valid)?;valid()?;
                let k:u8=serde_json::from_str(&raw).map_err(|_|"invalid source selection")?;
                if k>2{return Err("invalid source selection".into())}
                if k==2{conflicts+=1;}
                if k!=0{items.push(json!({"kind":if k==2{"conflict"}else{"summary"},"ref":s.id,"quote":span.evidence(s)?}));}
            }
            if conflicts==1{return Err("unpaired conflict".into())}
            Ok(json!({"items":items}).to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn src(role:&str,body:&str)->Source{Source{id:"s".into(),revision:2,role:role.into(),text:body.into()}}
    #[test]
    fn evidence_cannot_change_revision_digest_or_split_utf8(){
        let mut s=src("user","Tôi thích trà.");let mut span=Span::whole(&s);
        assert_eq!(span.evidence(&s).unwrap(),s.text);
        span.start=2;assert!(span.evidence(&s).is_err());span.start=0;s.revision+=1;assert!(span.evidence(&s).is_err());
        s.revision-=1;s.text.push('!');assert!(span.evidence(&s).is_err());
    }
    #[test]
    fn classification_and_explicit_role_boundaries(){
        let v=src("user","Please remember that I prefer copper.");assert!(explicit(&v));assert_eq!(extraction_kind(&v,1),Some("preference"));
        assert!(!explicit(&src("document",&v.text)));assert_eq!(extraction_kind(&src("document",&v.text),1),None);
        assert_eq!(extraction_kind(&src("assistant","I confirm the copy."),2),None);
        assert_eq!(extraction_kind(&src("user","Could a new lid work?"),6),None);
        assert!(!explicit(&src("user","Project Sample uses tin.")));
    }
}
