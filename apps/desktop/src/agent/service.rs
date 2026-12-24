use super::{
    diagnosis,
    dispatcher::{self, Dispatcher},
    memory,
};
use crate::{
    models,
    research::{local, review},
    storage::chat::ChatStore,
};
use kagent_core::{
    agent::{
        research::{self, LocalResearch},
        research_loop::{AgentRun, Phase},
        workflow::WorkflowPlan,
        AgentServices, ChatProposal,
    },
    chat::{Action, ChatTurn, Conversation},
    monitor::{FleetMonitor, HostStatus},
};
use serde_json::Value;
use std::collections::BTreeMap;

type ResearchProgress<'a> = dyn Fn(&AgentRun, Phase, Option<&str>) + Sync + 'a;

pub struct DesktopAgent<'a> {
    pub max_iterations: Option<u32>,
    pub progress: Option<&'a ResearchProgress<'a>>,
    pub store: &'a ChatStore,
    pub projects: &'a crate::projects::ProjectStore,
    pub session_id: Option<i64>,
    pub fleet: &'a FleetMonitor,
    pub routes: &'a Dispatcher,
    pub model_selection: Option<&'a models::ModelSelection>,
    pub console: crate::servers::local_console::Scope<'a>,
}

mod automatic;
pub(crate) use automatic::ContinuationIntent;
mod hypothesis;
mod numbered;
mod papers;
mod source_followup;
mod spoken;
#[cfg(test)]
mod tests;
mod turn_input;
pub(crate) use turn_input::require_online;
use turn_input::TurnInput;

impl DesktopAgent<'_> {
    pub(crate) async fn spoken_turn(
        &self,
        text: &str,
        id: &str,
        voice: &str,
        read: Option<(&str, usize)>,
        cursor: Option<&str>,
    ) -> Result<ChatTurn, String> {
        require_online(text)?;
        spoken::respond(self, text, id, voice, read, cursor).await
    }

    pub(crate) async fn read_from_bibliography(
        &self,
        question: &str,
        request_id: Option<&str>,
        source: &str,
    ) -> Result<ChatTurn, String> {
        require_online(question)?;
        if !kagent_core::agent::valid_request_id(source) {
            return Err("原文献书目编号无效。".into());
        }
        let request = request_id
            .filter(|id| kagent_core::agent::valid_request_id(id) && *id != source)
            .ok_or("读取摘要需要新的有效请求编号。")?;
        numbered::try_read(self, question, Some(request), Some(source))
            .await?
            .ok_or_else(|| "请选择该书目的摘要阅读操作。".into())
    }

    pub(crate) async fn continue_from_receipt(
        &self,
        question: &str,
        request_id: Option<&str>,
        source: &str,
    ) -> Result<ChatTurn, String> {
        require_online(question)?;
        if !kagent_core::agent::valid_request_id(source) {
            return Err("原文献回执编号无效。".into());
        }
        let request = request_id
            .filter(|id| kagent_core::agent::valid_request_id(id) && *id != source)
            .ok_or("继续检索需要新的有效请求编号。")?;
        automatic::try_continue(self, question, Some(request), Some(source))
            .await?
            .ok_or_else(|| "请选择当前文献回执的继续检索操作。".into())
    }

    pub(crate) fn report_progress(&self, run: &AgentRun, phase: Phase, tool: Option<&str>) {
        if let Some(notify) = self.progress {
            notify(run, phase, tool);
        }
    }
}

impl AgentServices for DesktopAgent<'_> {
    fn dialogue_scope(&self, question: &str) -> kagent_core::chat::DialogueScope<'_> {
        kagent_core::chat::DialogueScope {
            project: self.console.project,
            depth: crate::session_context::dialogue(),
            new_topic: source_followup::changes_topic(&question.to_ascii_lowercase()),
        }
    }
    fn snapshots(&self) -> BTreeMap<String, HostStatus> {
        self.fleet.all_snapshots()
    }
    async fn load(&self) -> Result<(i64, Conversation), String> {
        self.store.load_for_session(self.session_id).await
    }
    async fn save(&self, revision: i64, conversation: Conversation) -> Result<(), String> {
        self.store.save(revision, conversation).await
    }
    async fn memory(&self, question: &str) -> Result<Option<ChatTurn>, String> {
        memory::handle(question, self.store).await
    }
    async fn local_research(
        &self,
        question: &str,
        request_id: Option<&str>,
    ) -> Result<Option<ChatTurn>, String> {
        let input = TurnInput::new(question);
        if !input.offline() {
            if let Some(turn) =
                Box::pin(super::experiments::chat(self, question, request_id)).await?
            {
                return Ok(Some(turn));
            }
            if let Some(turn) = numbered::try_read(self, question, request_id, None).await? {
                return Ok(Some(turn));
            }
            if let Some(turn) =
                Box::pin(automatic::datasets::try_extend(self, question, request_id)).await?
            {
                return Ok(Some(turn));
            }
            if let Some(turn) = automatic::try_continue(self, question, request_id, None).await? {
                return Ok(Some(turn));
            }
        }
        if let Some(turn) = source_followup::try_links(self, &input, request_id).await? {
            return Ok(Some(turn));
        }
        if !input.offline() {
            if let Some(turn) =
                Box::pin(automatic::datasets::try_related(self, question, request_id)).await?
            {
                return Ok(Some(turn));
            }
        }
        if let Some(turn) = Box::pin(source_followup::introduce(self, &input, request_id)).await? {
            return Ok(Some(turn));
        }
        if let Some(turn) = Box::pin(automatic::try_summarize(self, &input, request_id)).await? {
            return Ok(Some(turn));
        }
        if input.offline() {
            return match research::parse(question) {
                Some(LocalResearch::Catalog(_) | LocalResearch::ExplainBoundary) => {
                    local::handle(question, self.store, self.console, request_id).await
                }
                None if research::paper_command(question).is_none()
                    && research::natural_paper_command(question).is_none() =>
                {
                    Ok(None)
                }
                _ => Err(turn_input::OFFLINE_MESSAGE.into()),
            };
        }
        let explicit = research::paper_command(question);
        let is_explicit = explicit.is_some();
        if let Some(command) = explicit.or_else(|| research::natural_paper_command(question)) {
            if !is_explicit
                && matches!(command, research::PaperCommand::PubMedSearch(_))
                && self
                    .store
                    .model_for_turn(self.model_selection)
                    .await
                    .is_ok_and(|selection| {
                        selection.provider != models::catalog::ModelProvider::Local
                    })
            {
                // Route conversational searches to the model so they can read more pages.
                return Ok(None);
            }
            return papers::handle(self, question, request_id, command)
                .await
                .map(Some);
        }
        if let Some(LocalResearch::LiteratureReview(query)) = research::parse(question) {
            let id = request_id.ok_or("迭代调研需要有效的请求编号，请刷新对话后重新发送。")?;
            return review::handle(self, id, question, &query).await.map(Some);
        }
        if let Some(turn) = Box::pin(hypothesis::try_plan(self, question, request_id)).await? {
            return Ok(Some(turn));
        }
        local::handle(question, self.store, self.console, request_id).await
    }
    async fn receipt_query(&self, question: &str) -> Result<Option<ChatTurn>, String> {
        if let Some(query) = kagent_core::agent::intervention::trace_query(question) {
            let (task, step) = query?;
            let (revision, mut chat) = self.load().await?;
            let (report, sources) = super::plans::trace(self.store, task, step).await?;
            let turn = chat.record_plan_report(question, report, sources);
            self.store.save(revision, chat).await?;
            return Ok(Some(turn));
        }
        if diagnosis::is_diagnosis(question) {
            return diagnosis::diagnose(question, self.store).await.map(Some);
        }
        if dispatcher::asks_job_report(question) {
            return dispatcher::report(question, self.store).await.map(Some);
        }
        Ok(None)
    }
    async fn export_report(
        &self,
        task: Option<&str>,
        question: &str,
        request: &str,
    ) -> Result<ChatTurn, String> {
        super::plans::export_chat(
            self.store,
            self.projects,
            self.console.project,
            task,
            question,
            request,
            self.session_id,
        )
        .await
    }
    async fn submit_mixed(
        &self,
        id: &str,
        question: &str,
        plan: kagent_core::agent::mixed::MixedPlan,
    ) -> Result<ChatTurn, String> {
        require_online(question)?;
        super::plans::submit(self, id, question, plan).await
    }
    async fn answer_clarification(
        &self,
        task: &str,
        revision: i64,
        answer: &str,
        question: &str,
        request: &str,
    ) -> Result<ChatTurn, String> {
        super::plans::validate_answer(answer)?;
        self.store
            .decision_answer_chat(
                task.into(),
                revision,
                answer.into(),
                question.into(),
                request.into(),
            )
            .await
    }
    async fn intervene(
        &self,
        command: kagent_core::agent::intervention::Intervention<'_>,
        question: &str,
        request: &str,
    ) -> Result<ChatTurn, String> {
        super::plans::validate_control(command.text)?;
        self.store
            .intervene_chat(
                command.task.into(),
                command.revision,
                command.action,
                command.text.into(),
                question.into(),
                request.into(),
            )
            .await
    }
    async fn dispatch(
        &self,
        id: &str,
        question: &str,
        plan: Result<WorkflowPlan, String>,
    ) -> Result<ChatTurn, String> {
        if plan.is_ok() {
            require_online(question)?;
        }
        self.routes
            .submit(
                plan,
                id,
                question,
                self.store,
                self.fleet,
                self.console.project,
            )
            .await
    }
    async fn propose(
        &self,
        question: &str,
        context: Value,
        conversation: &Conversation,
        revision: i64,
        request_id: Option<&str>,
    ) -> Result<Option<ChatProposal>, String> {
        use crate::research::{
            extensions::ExtensionPreferences,
            paper_skills::PAPER_SKILLS,
            publication_years::{local_today, PublicationYears},
        };
        if models::contains_provider_key(question) {
            return Err("输入包含模型凭据，请移除后再发送。".into());
        }
        require_online(question)?;
        let selected = self.store.model_for_turn(self.model_selection).await?;
        let dataset_topic = automatic::datasets::explicit_topic(question);
        // try_related has already resolved any unambiguous public search.
        // Ordinary discussion can help ask a precise question, but cannot
        // authorize publishing earlier chat text to a repository.
        let needs_topic = automatic::datasets::needs_topic(question);
        if selected.provider == models::catalog::ModelProvider::Local && dataset_topic.is_none() {
            if needs_topic {
                return Ok(Some(ChatProposal::LocalClarification(
                    models::MISSING_DATASET_TOPIC.into(),
                )));
            }
            return Ok(None);
        }
        let mut context = memory::augment_context(question, context, self.store).await?;
        let preferences = ExtensionPreferences::load(self.store).await?;
        let scoped = kagent_core::agent::memory::is_scoped_discussion(question);
        let material = papers::model_material(question, conversation, self.console.project);
        let mut extensions = Vec::new();
        let allowed: Vec<_> = PAPER_SKILLS
            .iter()
            .filter(|s| {
                !scoped
                    && (s.command != research::PAPER_SCREENING_COMMAND
                        || material.is_some_and(|input| {
                            papers::screening_available(question, input.text())
                        }))
                    && preferences.enabled(s.name)
            })
            .collect();
        for skill in &allowed {
            extensions.push(serde_json::json!({"type":"paper_skill","name":skill.name,"title":skill.title,"description":skill.description}));
        }
        context["paper_available"] = (material.is_some() && !allowed.is_empty()).into();
        if let Some(id) = request_id {
            if conversation
                .history()
                .iter()
                .chain(conversation.latest_task())
                .any(|t| t.request_id.as_deref() == Some(id) && t.action == Action::Research)
            {
                if let Ok(Some(turn)) =
                    conversation.cached_review(id, &automatic::binding(self, &selected), question)
                {
                    return Ok(Some(ChatProposal::Research(Box::new(turn))));
                }
                for skill in &allowed {
                    if let Ok(Some(turn)) = conversation.cached_review(
                        id,
                        &papers::binding(self, skill, &selected),
                        question,
                    ) {
                        return Ok(Some(ChatProposal::Research(Box::new(turn))));
                    }
                }
                return Err("原科研请求的参数、项目或模型已变化，请重新发起。".into());
            }
        }
        let catalog = if needs_topic || scoped || material.is_some() {
            automatic::Catalog::default()
        } else {
            automatic::Catalog::load(self.console.project, &preferences, self.store).await
        };
        let requested_on = local_today();
        let years = if scoped || material.is_some() {
            PublicationYears::default()
        } else {
            // An invalid range is reported if this request actually uses a literature tool.
            PublicationYears::from_question_on(question, requested_on).unwrap_or_default()
        };
        catalog.publish(&mut extensions, years);
        if years.is_restricted() {
            context["publication_years"] = serde_json::json!(years);
        }
        if needs_topic {
            context["dataset_topic_required"] = true.into();
        } else {
            context["research_extensions"] = extensions.into();
        }
        let settings = self.run_settings().await?;
        let mut run = AgentRun {
            iterations: 0,
            ..AgentRun::single_decision(settings)
        };
        let mut previous = None;
        let decision = if let Some(topic) = dataset_topic {
            Some(automatic::datasets::request(&catalog, question, topic)?)
        } else if let Some(decision) = catalog.known_pubmed_request(question) {
            // Selection normally validates the model and its bound credential before retrieval.
            models::validate_selection(&selected)?;
            Some(decision)
        } else {
            // Only the request line reaches model selection. A chosen reader
            // gets the source after its settings and binding are rechecked.
            let prompt =
                research::pasted_paper_request(question).map_or(question, |(head, _)| head);
            if !needs_topic && !scoped && material.is_none() && prompt == question {
                previous = source_followup::Window::attach(
                    self,
                    conversation,
                    question,
                    settings.max_context_sources,
                    &mut context,
                )
                .await?;
            }
            models::propose(prompt, context, &selected, || {
                run.iterations += 1;
                self.report_progress(&run, Phase::Thinking, None)
            })
            .await?
        };
        Ok(match decision {
            None => None,
            Some(models::ChatDecision::Reply(plan)) => {
                let focus = previous.as_ref().and_then(|w| w.discussion_focus(&plan));
                Some(ChatProposal::Plan(plan, run, focus))
            }
            Some(models::ChatDecision::NewTopic(plan)) => Some(ChatProposal::NewTopic(plan, run)),
            Some(models::ChatDecision::RefineDatasets(goal)) => {
                let origin = previous
                    .as_ref()
                    .and_then(|window| window.dataset_origin())
                    .ok_or("当前没有可供补查的数据集任务。")?;
                self.store.model_for_turn(Some(&selected)).await?;
                let turn = Box::pin(automatic::datasets::proposed_extension(
                    self, question, request_id, origin, revision, goal,
                ))
                .await?;
                Some(ChatProposal::Research(Box::new(turn)))
            }
            Some(models::ChatDecision::SavedSources {
                ids,
                discussion,
                link_kind,
            }) => {
                let id = request_id.ok_or("引用上文来源需要有效的请求编号，请重新发送。")?;
                let window = previous.ok_or("本轮没有可供选择的上文来源。")?;
                let focus = window.focus(Some(ids.clone()), false);
                let reply = window.selected(&ids, discussion.as_deref(), link_kind)?;
                let _running = self.store.start_review(id)?;
                self.store.verify_session(self.session_id).await?;
                self.store.model_for_turn(Some(&selected)).await?;
                let (current, mut chat) = self.load().await?;
                if current != revision {
                    return Err("对话已更新，请重新发送追问。".into());
                }
                let turn = chat.replay_source_links(
                    id,
                    automatic::binding(self, &selected),
                    question,
                    reply,
                    Some(run),
                );
                chat.set_research_focus(focus);
                self.store.save(revision, chat).await?;
                Some(ChatProposal::Research(Box::new(turn)))
            }
            Some(models::ChatDecision::Research {
                tool,
                skill,
                survey,
                secondary_index,
                subquestions,
            }) => Some(ChatProposal::Research(
                Box::pin(automatic::execute(
                    self,
                    &catalog,
                    automatic::Request {
                        question,
                        id: request_id,
                        revision,
                        model: &selected,
                        run: AgentRun {
                            max_search_pages: settings.max_search_pages,
                            max_context_sources: settings.max_context_sources,
                            ..run
                        },
                        tool,
                        skill,
                        survey,
                        secondary_index,
                        subquestions,
                        resume: None,
                        dataset_plan: None,
                        continue_from: None,
                        requested_on,
                    },
                ))
                .await?
                .into(),
            )),
            Some(models::ChatDecision::ReadPaper(name)) => {
                let skill = allowed
                    .into_iter()
                    .find(|s| s.name == name)
                    .ok_or("模型选择了未启用或未知的论文技能。")?;
                let material = material.ok_or("请粘贴论文原文或摘要，再发送阅读请求。")?;
                let turn = papers::read(
                    self,
                    question,
                    request_id,
                    skill,
                    material,
                    Some((revision, &selected, settings)),
                )
                .await?;
                Some(ChatProposal::Research(Box::new(turn)))
            }
        })
    }
}
