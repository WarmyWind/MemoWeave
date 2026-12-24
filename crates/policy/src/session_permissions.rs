//! Execution approval is orthogonal to perception, memory and evidence access.
//! Core binds opaque resources and parameter hashes; model text grants nothing.
use crate::Resource;
use memoweave_domain::{Epochs,RunId,Validate};
use schemars::JsonSchema;
use serde::{Deserialize,Serialize};
use std::collections::{BTreeMap,BTreeSet};

#[derive(Debug,Clone,Copy,Default,PartialEq,Eq,Serialize,Deserialize,JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum SessionMode { #[default] RequestApproval, AutoApprove, FullAccess }
/// Native adapter binding, never deserialized from a model or UI request.
/// A query-only adapter has no Core tool callback and cannot receive tickets.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum BackendToolControl { CoreMediated, Unavailable }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize,JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum ToolImpact { Read, CreateFile, ModifyFile, Delete, Send, Execute, ComputerControl, Network, Install }
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize,JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolIntent {
    pub call:RunId,
    pub tool:String,
    pub parameters_sha256:String,
    pub resource:Resource,
    pub impact:ToolImpact,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum SessionDecision { Approved{ticket:RunId}, Ask{ticket:RunId} }
#[derive(Debug,thiserror::Error,PartialEq,Eq)]
pub enum SessionError {
    #[error("invalid_tool_intent")] Invalid,
    #[error("session_scope_denied")] Denied,
    #[error("approval_stale")] Stale,
    #[error("approval_not_confirmed")] Pending,
    #[error("approval_not_found")] Missing,
    #[error("approval_queue_full")] Capacity,
}
struct Ticket {intent:ToolIntent,approved:bool,revision:u64,epochs:Epochs,expires_ms:u64}
pub struct SessionPermissions {
    session:RunId,
    backend:BackendToolControl,
    mode:SessionMode,
    revision:u64,
    epochs:Epochs,
    resources:BTreeSet<Resource>,
    tickets:BTreeMap<RunId,Ticket>,
    started_calls:BTreeSet<RunId>,
    last_clock:u64,
}
impl SessionPermissions {
    pub fn new(session:RunId,epochs:Epochs,resources:BTreeSet<Resource>,backend:BackendToolControl)->Result<Self,SessionError>{
        epochs.validate().map_err(|_|SessionError::Invalid)?;
        if resources.len()>128 {return Err(SessionError::Invalid);}
        Ok(Self{session,backend,mode:SessionMode::default(),revision:1,epochs,resources,tickets:BTreeMap::new(),started_calls:BTreeSet::new(),last_clock:0})
    }
    pub fn session(&self)->RunId {self.session}
    pub fn mode(&self)->SessionMode {self.mode}
    pub fn revision(&self)->u64 {self.revision}
    pub fn contains_resource(&self,resource:&Resource)->bool {self.resources.contains(resource)}
    pub fn change(&mut self,expected:u64,mode:SessionMode,epochs:Epochs,resources:BTreeSet<Resource>)->Result<(),SessionError>{
        if self.backend!=BackendToolControl::CoreMediated {return Err(SessionError::Denied);}
        if expected!=self.revision {return Err(SessionError::Stale);}
        epochs.validate().map_err(|_|SessionError::Invalid)?;
        if resources.len()>128 || self.revision>=9_007_199_254_740_991 {return Err(SessionError::Invalid);}
        self.tickets.clear();self.revision+=1;self.mode=mode;self.epochs=epochs;self.resources=resources;Ok(())
    }
    fn clock(&mut self,now:u64)->Result<(),SessionError>{
        if now<self.last_clock {self.tickets.clear();return Err(SessionError::Stale);}
        self.last_clock=now;self.tickets.retain(|_,t|t.expires_ms>now);Ok(())
    }
    /// `base_permitted` must come from the real current Core authority, not IPC.
    pub fn request(&mut self,intent:ToolIntent,now:u64,current:&Epochs,base_permitted:bool,backend_can_enforce:bool)->Result<SessionDecision,SessionError>{
        self.clock(now)?;
        if intent.tool.is_empty() || intent.tool.len()>128 || !intent.tool.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'.')
            || intent.parameters_sha256.len()!=64 || !intent.parameters_sha256.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)) {return Err(SessionError::Invalid);}
        if current!=&self.epochs {self.tickets.clear();return Err(SessionError::Stale);}
        if self.backend!=BackendToolControl::CoreMediated || !base_permitted || !backend_can_enforce || !self.resources.contains(&intent.resource){return Err(SessionError::Denied);}
        if self.started_calls.contains(&intent.call) {return Err(SessionError::Invalid);}
        if self.tickets.len()>=128 || self.started_calls.len()>=128 {return Err(SessionError::Capacity);}
        // One active authorization per exact call. A changed parameter set cannot
        // borrow an earlier authorization and must be presented to the user again.
        if self.tickets.values().any(|t|t.intent.call==intent.call) {return Err(SessionError::Invalid);}
        let approved=match self.mode {SessionMode::RequestApproval=>intent.impact==ToolImpact::Read,SessionMode::AutoApprove=>matches!(intent.impact,ToolImpact::Read|ToolImpact::CreateFile),SessionMode::FullAccess=>true};
        let id=RunId::new();let expires_ms=now.checked_add(60_000).ok_or(SessionError::Invalid)?;
        self.tickets.insert(id,Ticket{intent,approved,revision:self.revision,epochs:current.clone(),expires_ms});
        Ok(if approved {SessionDecision::Approved{ticket:id}} else {SessionDecision::Ask{ticket:id}})
    }
    /// Called only by the explicit native user approval handler.
    pub fn confirm(&mut self,id:RunId,now:u64,current:&Epochs)->Result<(),SessionError>{
        self.clock(now)?;
        let t=self.tickets.get_mut(&id).ok_or(SessionError::Missing)?;
        if t.epochs!=*current||t.revision!=self.revision {self.tickets.remove(&id);return Err(SessionError::Stale);}
        t.approved=true;Ok(())
    }
    /// Final, one-use gate immediately before performing the exact side effect.
    pub fn consume(&mut self,id:RunId,session:RunId,intent:&ToolIntent,now:u64,current:&Epochs,base_permitted:bool)->Result<(),SessionError>{
        self.clock(now)?;
        let t=self.tickets.remove(&id).ok_or(SessionError::Missing)?;
        if session!=self.session||t.intent!=*intent||t.epochs!=*current||t.revision!=self.revision {return Err(SessionError::Stale);}
        if !base_permitted||!self.resources.contains(&intent.resource) {return Err(SessionError::Denied);}
        if !t.approved {return Err(SessionError::Pending);}
        // Record before dispatch: a failing/uncertain callback may already have
        // committed a side effect. Mode changes/cancel must not permit replay.
        if self.started_calls.len()>=128 {return Err(SessionError::Capacity);}
        if !self.started_calls.insert(intent.call) {return Err(SessionError::Invalid);}
        Ok(())
    }
    pub fn cancel(&mut self){self.tickets.clear();}
}
