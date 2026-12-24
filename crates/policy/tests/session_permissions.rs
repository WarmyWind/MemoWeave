use memoweave_domain::*;
use memoweave_policy::{Channel,Resource,session_permissions::*};
use std::collections::BTreeSet;
fn epochs()->Epochs {Epochs{policy:3,deletion:1}}
fn resource()->Resource {Resource{channel:Channel::OutputDirectory,id:"native-selection-opaque".into()}}
fn intent(impact:ToolImpact)->ToolIntent {ToolIntent{call:RunId::new(),tool:"files.write_new".into(),parameters_sha256:"a".repeat(64),resource:resource(),impact}}
fn manager()->SessionPermissions {SessionPermissions::new(RunId::new(),epochs(),BTreeSet::from([resource()]),BackendToolControl::CoreMediated).unwrap()}
fn token(d:SessionDecision)->RunId {match d {SessionDecision::Approved{ticket}|SessionDecision::Ask{ticket}=>ticket}}

#[test]
fn full_three_by_nine_matrix_is_enforced_without_conflating_base_permissions(){
    for mode in [SessionMode::RequestApproval,SessionMode::AutoApprove,SessionMode::FullAccess] {
        let mut m=manager();m.change(1,mode,epochs(),BTreeSet::from([resource()])).unwrap();
        for impact in [ToolImpact::Read,ToolImpact::CreateFile,ToolImpact::ModifyFile,ToolImpact::Delete,ToolImpact::Send,ToolImpact::Execute,ToolImpact::ComputerControl,ToolImpact::Network,ToolImpact::Install] {
            let i=intent(impact);let d=m.request(i,1,&epochs(),true,true).unwrap();
            let expected=mode==SessionMode::FullAccess || impact==ToolImpact::Read || (mode==SessionMode::AutoApprove&&impact==ToolImpact::CreateFile);
            assert_eq!(matches!(d,SessionDecision::Approved{..}),expected,"{mode:?}/{impact:?}");
        }
        assert_eq!(m.request(intent(ToolImpact::Read),1,&epochs(),false,true).unwrap_err(),SessionError::Denied);
        assert_eq!(m.request(intent(ToolImpact::Read),1,&epochs(),true,false).unwrap_err(),SessionError::Denied);
    }
}

#[test]
fn explicit_approval_is_exact_single_use_and_session_bound(){
    let mut m=manager();let i=intent(ToolImpact::CreateFile);let id=token(m.request(i.clone(),1,&epochs(),true,true).unwrap());
    m.confirm(id,2,&epochs()).unwrap();let mut changed=i.clone();changed.parameters_sha256="b".repeat(64);
    assert_eq!(m.consume(id,m.session(),&changed,3,&epochs(),true).unwrap_err(),SessionError::Stale);
    assert_eq!(m.consume(id,m.session(),&i,4,&epochs(),true).unwrap_err(),SessionError::Missing);
    let id=token(m.request(i.clone(),5,&epochs(),true,true).unwrap());m.confirm(id,6,&epochs()).unwrap();
    assert_eq!(m.consume(id,RunId::new(),&i,7,&epochs(),true).unwrap_err(),SessionError::Stale);
    let id=token(m.request(i.clone(),8,&epochs(),true,true).unwrap());m.confirm(id,9,&epochs()).unwrap();
    m.consume(id,m.session(),&i,10,&epochs(),true).unwrap();
    assert_eq!(m.consume(id,m.session(),&i,11,&epochs(),true).unwrap_err(),SessionError::Missing);
}

#[test]
fn revoke_mode_change_expiry_and_clock_rollback_invalidate_tickets(){
    let mut m=manager();let i=intent(ToolImpact::CreateFile);let id=token(m.request(i.clone(),1,&epochs(),true,true).unwrap());
    m.change(1,SessionMode::FullAccess,epochs(),BTreeSet::from([resource()])).unwrap();assert_eq!(m.confirm(id,2,&epochs()).unwrap_err(),SessionError::Missing);
    let id=token(m.request(i.clone(),3,&epochs(),true,true).unwrap());let mut revoked=epochs();revoked.deletion+=1;
    assert_eq!(m.consume(id,m.session(),&i,4,&revoked,true).unwrap_err(),SessionError::Stale);
    let id=token(m.request(i.clone(),5,&epochs(),true,true).unwrap());assert_eq!(m.confirm(id,60005,&epochs()).unwrap_err(),SessionError::Missing);
    assert_eq!(m.request(i,1,&epochs(),true,true).unwrap_err(),SessionError::Stale);
}

#[test]
fn full_access_cannot_revive_deleted_sources_or_unsupported_backends(){
    let mut m=manager();m.change(1,SessionMode::FullAccess,epochs(),BTreeSet::from([resource()])).unwrap();
    let i=intent(ToolImpact::Read);let id=token(m.request(i.clone(),1,&epochs(),true,true).unwrap());
    assert_eq!(m.consume(id,m.session(),&i,2,&epochs(),false).unwrap_err(),SessionError::Denied);
    let mut v=serde_json::to_value(intent(ToolImpact::Read)).unwrap();v["approved_by_model"]=true.into();assert!(serde_json::from_value::<ToolIntent>(v).is_err());
}

#[test]
fn native_backend_binding_cannot_be_upgraded_by_later_enforcement_flags(){
    let mut m=SessionPermissions::new(RunId::new(),epochs(),BTreeSet::from([resource()]),BackendToolControl::Unavailable).unwrap();
    for mode in [SessionMode::RequestApproval,SessionMode::AutoApprove,SessionMode::FullAccess] {
        assert_eq!(m.change(1,mode,epochs(),BTreeSet::from([resource()])).unwrap_err(),SessionError::Denied);
        assert_eq!(m.revision(),1);
        for impact in [ToolImpact::Read,ToolImpact::CreateFile,ToolImpact::ModifyFile,ToolImpact::Delete,ToolImpact::Send,ToolImpact::Execute,ToolImpact::ComputerControl,ToolImpact::Network,ToolImpact::Install] {
            assert_eq!(m.request(intent(impact),1,&epochs(),true,true).unwrap_err(),SessionError::Denied);
        }
    }
    assert_eq!(m.confirm(RunId::new(),2,&epochs()).unwrap_err(),SessionError::Missing);
}

#[test]
fn consumed_calls_stay_used_across_mode_change_cancel_and_clock_rollback(){
    let mut m=manager();m.change(1,SessionMode::FullAccess,epochs(),BTreeSet::from([resource()])).unwrap();
    let call=intent(ToolImpact::CreateFile);let ticket=token(m.request(call.clone(),1,&epochs(),true,true).unwrap());
    m.consume(ticket,m.session(),&call,2,&epochs(),true).unwrap();
    m.change(2,SessionMode::AutoApprove,epochs(),BTreeSet::from([resource()])).unwrap();
    assert_eq!(m.request(call.clone(),3,&epochs(),true,true).unwrap_err(),SessionError::Invalid);
    m.cancel();assert_eq!(m.request(call.clone(),4,&epochs(),true,true).unwrap_err(),SessionError::Invalid);
    assert_eq!(m.request(call.clone(),1,&epochs(),true,true).unwrap_err(),SessionError::Stale);
    assert_eq!(m.request(call,5,&epochs(),true,true).unwrap_err(),SessionError::Invalid);
}

#[test]
fn executed_call_history_is_bounded_without_forgetting_earlier_calls(){
    let mut m=manager();
    for _ in 0..128 {let call=intent(ToolImpact::Read);let ticket=token(m.request(call.clone(),1,&epochs(),true,true).unwrap());m.consume(ticket,m.session(),&call,1,&epochs(),true).unwrap();}
    assert_eq!(m.request(intent(ToolImpact::Read),2,&epochs(),true,true).unwrap_err(),SessionError::Capacity);
    m.change(1,SessionMode::FullAccess,epochs(),BTreeSet::from([resource()])).unwrap();
    assert_eq!(m.request(intent(ToolImpact::Read),3,&epochs(),true,true).unwrap_err(),SessionError::Capacity);
}
