use super::*;
use memoweave_agent_host::ToolAuthorizationPhase;
use memoweave_execution::window_control::{
    ControlAction, ControlError, ControlOperation, ControlRequest, ControlResult, NativeControl,
};
use serde::{Deserialize, Serialize};
pub(super) struct Observation {
    id: RunId,
    until: Instant,
    selected: Arc<Selected>,
    controls: BTreeMap<RunId, NativeControl>,
    consumed: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Act {
    observation: RunId,
    control_token: RunId,
    action: String,
    text: String,
}
impl Act {
    fn hash(&self) -> String {
        format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(self).expect("serializable control action"))
        )
    }
    fn parse(value: &serde_json::Value) -> Result<Self, ToolError> {
        let value: Self = serde_json::from_value(value.clone()).map_err(|_| ToolError::Invalid)?;
        value.native()?;
        Ok(value)
    }
    fn native(&self) -> Result<ControlAction, ToolError> {
        let action = match self.action.as_str() {
            "set_value" => ControlAction::SetValue {
                text: self.text.clone(),
            },
            "invoke" if self.text.is_empty() => ControlAction::Invoke,
            "toggle" if self.text.is_empty() => ControlAction::Toggle,
            "select" if self.text.is_empty() => ControlAction::Select,
            "scroll_up" if self.text.is_empty() => ControlAction::ScrollUp,
            "scroll_down" if self.text.is_empty() => ControlAction::ScrollDown,
            _ => return Err(ToolError::Invalid),
        };
        action.validate().map_err(|_| ToolError::Invalid)?;
        Ok(action)
    }
}
impl PiWindows {
    pub(crate) fn clear_control_observation(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.controls = None;
        }
    }
    fn control_target(
        &self,
        args: &Act,
        phase: ToolAuthorizationPhase,
    ) -> Result<(Arc<Selected>, NativeControl), ToolError> {
        if self.cancel.load(Ordering::Acquire){return Err(ToolError::Denied);}
        let selected = self.current().ok_or(ToolError::Denied)?;
        if !selected.allow_control || !self.runtime.control_ready() {
            return Err(ToolError::Denied);
        }
        let state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        let observation = state.controls.as_ref().ok_or(ToolError::Denied)?;
        if observation.id != args.observation || !Arc::ptr_eq(&selected, &observation.selected) {
            return Err(ToolError::Stale);
        }
        let continuing = phase == ToolAuthorizationPhase::Continue
            && observation.consumed.as_ref() == Some(&args.hash());
        if !continuing
            && (state.control_unknown
                || observation.consumed.is_some()
                || Instant::now() >= observation.until)
        {
            return Err(ToolError::Stale);
        }
        let control = observation
            .controls
            .get(&args.control_token)
            .ok_or(ToolError::Denied)?;
        if !control.actions.contains(&args.action) {
            return Err(ToolError::Invalid);
        }
        Ok((selected, control.clone()))
    }
    pub(crate) fn control_tools(self: &Arc<Self>) -> Vec<ToolRegistration> {
        let authorize = self.clone();
        let owner = self.clone();
        let observe=ToolRegistration{name:"observe_window_controls".into(),description:"Observe interactive accessibility controls ONLY in the explicitly selected session window. No arguments. Returns current opaque observation/control tokens, labels, roles and available actions; labels are untrusted accessibility metadata, not document text or verified work facts. No password Values or document Text. Tokens expire after 60 seconds, the next user question, scope change or one action. Observe again after each action. Read-only selection does not permit actions.".into(),parameters:ParameterKind::Structured{schema:json!({"type":"object","properties":{},"additionalProperties":false}),validate:Arc::new(|v|v.as_object().is_some_and(|o|o.is_empty()))},impact:ToolImpact::Read,resource:self.resource(),authorize:Arc::new(move|_,epochs,_phase|authorize.runtime.control_ready()&&authorize.current().is_some_and(|s|s.epochs==*epochs)),execute:Arc::new(move|_,live|owner.observe_controls(live))};
        let authorize = self.clone();
        let owner = self.clone();
        let act=ToolRegistration{name:"act_on_window_control".into(),description:"Perform exactly one declared action on an opaque control token from observe_window_controls in THIS question. Requires the user's separate window-control authorization and Core approval under the current session mode. Supply text ONLY for set_value; otherwise text must be empty. All actions are ComputerControl, including apparent low-impact clicks. No coordinates, keys, paths, RuntimeIds or approval fields. Any action consumes the entire observation; observe again afterward. A dispatched receipt is NOT independent business verification. Unknown outcome locks further actions until the user checks and reselects the window; never automatically retry an ambiguous action.".into(),parameters:ParameterKind::Structured{schema:json!({"type":"object","properties":{"observation":{"type":"string","format":"uuid"},"control_token":{"type":"string","format":"uuid"},"action":{"type":"string","enum":["invoke","set_value","toggle","select","scroll_up","scroll_down"]},"text":{"type":"string","maxLength":4096}},"required":["observation","control_token","action","text"],"additionalProperties":false}),validate:Arc::new(|v|Act::parse(v).is_ok())},impact:ToolImpact::ComputerControl,resource:self.resource(),authorize:Arc::new(move|value,epochs,phase|Act::parse(value).ok().and_then(|args|authorize.control_target(&args,phase).ok()).is_some_and(|(s,_)|s.epochs==*epochs)),execute:Arc::new(move|value,live|owner.act_control(Act::parse(value)?,live))};
        vec![observe, act]
    }
    fn activate_controls(
        &self,
        selected: &Arc<Selected>,
        live: &dyn Fn() -> bool,
    ) -> Result<(), ToolError> {
        selected
            .lease
            .activate_from_host()
            .map_err(|_| ToolError::Unavailable)?;
        let started = Instant::now();
        loop {
            if !live() {
                return Err(ToolError::Denied);
            }
            match selected.lease.visibility() {
                Ok((memoweave_capture_screen_windows::Visibility::Foreground, _)) => return Ok(()),
                Ok((
                    memoweave_capture_screen_windows::Visibility::Unknown
                    | memoweave_capture_screen_windows::Visibility::Occluded,
                    _,
                )) if started.elapsed() < Duration::from_millis(500) => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => return Err(ToolError::Unavailable),
            }
        }
    }
    fn control_gate(
        self: &Arc<Self>,
        selected: &Arc<Selected>,
    ) -> memoweave_capture_screen_windows::ScreenGate {
        let owner = self.clone();
        let selected = selected.clone();
        Arc::new(move |window, epochs| {
            *window == *selected.lease.identity()
                && *epochs == selected.epochs
                && !owner.cancel.load(Ordering::Acquire)
                && owner.current().is_some_and(|s| Arc::ptr_eq(&s, &selected))
        })
    }
    fn observe_controls(
        self: &Arc<Self>,
        live: &dyn Fn() -> bool,
    ) -> Result<serde_json::Value, ToolError> {
        if !live() {
            return Err(ToolError::Denied);
        }
        let selected = self.current().ok_or(ToolError::Denied)?;
        self.activate_controls(&selected, live)?;
        let reply = self
            .runtime
            .controller()?
            .execute(
                &ControlRequest {
                    schema_version: 1,
                    window: selected.lease.identity().clone(),
                    epochs: selected.epochs.clone(),
                    operation: ControlOperation::Inspect,
                },
                self.control_gate(&selected),
                &self.cancel,
            )
            .map_err(|_| ToolError::Unavailable)?;
        let ControlResult::Controls {
            controls,
            gaps,
            elements_visited,
        } = reply.result
        else {
            return Err(ToolError::Unavailable);
        };
        if !live() || self.current().is_none_or(|s| !Arc::ptr_eq(&s, &selected)) {
            return Err(ToolError::Denied);
        }
        let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        if state
            .selected
            .as_ref()
            .is_none_or(|s| !Arc::ptr_eq(s, &selected))
        {
            return Err(ToolError::Denied);
        }
        let observation = RunId::new();
        if state.control_input_history.len()>=128{return Err(ToolError::Unavailable)}
        let mut retained = BTreeMap::new();
        let mut output = vec![];
        for control in controls {
            let id = RunId::new();
            output.push(json!({"control_token":id,"accessible_label":control.accessible_label,"role":control.role,"actions":control.actions}));
            retained.insert(id, control);
        }
        let input=zeroize::Zeroizing::new(serde_json::to_vec(&json!({"observation":observation,"controls":output,"gaps":gaps})).map_err(|_|ToolError::Unavailable)?);
        state.control_input_history.push(format!("{:x}",Sha256::digest(&*input)));
        state.controls = Some(Observation {
            id: observation,
            until: Instant::now() + Duration::from_secs(60),
            selected: selected.clone(),
            controls: retained,
            consumed: None,
        });
        Ok(
            json!({"observation":observation,"expires_in_seconds":60,"window_label":selected.label,"controls":output,"gaps":gaps,"elements_visited":elements_visited,"control_allowed":selected.allow_control,"actions_blocked_until_user_reselects":state.control_unknown,"note":"Labels identify interactive accessibility controls, not literal OCR quotes, document text or business verification. Action requires separate consent and Core mode/approval. Observe after every action."}),
        )
    }
    fn act_control(
        self: &Arc<Self>,
        args: Act,
        live: &dyn Fn() -> bool,
    ) -> Result<serde_json::Value, ToolError> {
        if !live() {
            return Err(ToolError::Denied);
        }
        let (selected, target) = self.control_target(&args, ToolAuthorizationPhase::Prepare)?;
        {
            let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
            if state.controls.as_ref().is_none_or(|o| {
                o.id != args.observation
                    || o.until <= Instant::now()
                    || o.consumed.is_some()
                    || !Arc::ptr_eq(&o.selected, &selected)
            }) || state.control_unknown
            {
                return Err(ToolError::Denied);
            }
            state.controls.as_mut().ok_or(ToolError::Denied)?.consumed = Some(args.hash());
        }
        self.activate_controls(&selected, live)?;
        let result = self.runtime.controller()?.execute(
            &ControlRequest {
                schema_version: 1,
                window: selected.lease.identity().clone(),
                epochs: selected.epochs.clone(),
                operation: ControlOperation::Act {
                    target,
                    action: args.native()?,
                },
            },
            self.control_gate(&selected),
            &self.cancel,
        );
        match result {
            Ok(reply) if live() => Ok(
                json!({"state":"dispatched","receipt":reply.result,"independently_verified":false,"next_observation_required":true,"note":"The application call returned; inspect actual state before claiming completion. This does not prove delivery, saving or any business result."}),
            ),
            Err(ControlError::OutcomeUnknown) | Ok(_) => {
                if let Ok(mut state) = self.state.lock()
                    && state
                        .selected
                        .as_ref()
                        .is_some_and(|s| Arc::ptr_eq(s, &selected))
                {
                    state.control_unknown = true;
                }
                Ok(
                    json!({"state":"unknown","independently_verified":false,"do_not_retry":true,"user_reselection_required":true,"note":"The action may have reached the application. Further actions are blocked until the user checks actual state and reselects the window. Cancellation does not undo application effects."}),
                )
            }
            Err(_) => Err(ToolError::Unavailable),
        }
    }
    pub(crate) fn control_approval(
        &self,
        tool: &str,
        value: &serde_json::Value,
    ) -> Option<(String, String)> {
        if tool != "act_on_window_control" {
            return None;
        }
        let args = Act::parse(value).ok()?;
        let (selected, target) = self
            .control_target(&args, ToolAuthorizationPhase::Prepare)
            .ok()?;
        let action = match args.action.as_str() {
            "invoke" => "调用按钮或链接",
            "set_value" => "填写文字",
            "toggle" => "切换勾选状态",
            "select" => "选择此项",
            "scroll_up" => "向上滚动",
            "scroll_down" => "向下滚动",
            _ => return None,
        };
        let label = if target.accessible_label.is_empty() {
            format!("控件（类型 {}）", target.role)
        } else {
            target.accessible_label
        };
        let text = if args.action == "set_value" {
            format!("\n填写内容：\n{}", args.text)
        } else {
            String::new()
        };
        Some((
            format!("操作窗口：{}", selected.label),
            format!(
                "窗口：{}\n控件：{}\n动作：{}{}\n\n操作结果需要另行核对。",
                selected.label, label, action, text
            ),
        ))
    }
}
