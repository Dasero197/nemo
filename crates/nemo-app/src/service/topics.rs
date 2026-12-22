//! Taxonomie des topics : création, relations et rattachements aux séances et supports.

use super::*;

impl NemoApp {
    /// Liste les topics du cours explicitement donné ou déterminé depuis le contexte courant.
    /// Cette lecture ne modifie jamais le contexte de navigation.
    pub fn list_topics(&self, course_reference: Option<&str>) -> Result<Vec<Topic>, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        Ok(self.repository.list_topics(course.id)?)
    }

    /// Cas d'usage typé de consultation des notions canoniques.
    #[tracing::instrument(skip_all, fields(operation = "topics.list_topics"))]
    pub fn list_topics_use_case(
        &self,
        input: &crate::ListTopicsInput,
    ) -> Result<ApplicationResult<Vec<Topic>>, AppError> {
        self.list_topics(input.course_reference.as_deref()).map(ApplicationResult::ok)
    }

    /// Compare les formulations de topics sans modifier la taxonomie.
    /// Cas d'usage typé de comparaison non destructive des formulations de topics.
    #[tracing::instrument(skip_all, fields(operation = "topics.compare_topic_formulations"))]
    pub fn compare_topic_formulations_use_case(
        &self,
        input: &crate::CompareTopicFormulationsInput,
    ) -> Result<ApplicationResult<Vec<ResourceSimilarity>>, AppError> {
        self.compare_topic_formulations(input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    pub fn compare_topic_formulations(
        &self,
        course_reference: Option<&str>,
    ) -> Result<Vec<ResourceSimilarity>, AppError> {
        let topics = self.list_topics(course_reference)?;
        let mut comparisons = Vec::new();
        for left_index in 0..topics.len() {
            let left = &topics[left_index];
            for right in topics.iter().skip(left_index + 1) {
                let result = crate::compare_resource_text(
                    &left.id.to_string(),
                    &left.name,
                    &right.id.to_string(),
                    &right.name,
                );
                if result.exact_duplicate || result.similarity_percent >= 60 {
                    comparisons.push(result);
                }
            }
        }
        Ok(comparisons)
    }

    /// Crée une notion canonique manuelle et approuvée.
    pub fn create_topic(
        &self,
        name: &str,
        course_reference: Option<&str>,
        parent_reference: Option<&str>,
        aliases: Vec<String>,
        description: Option<&str>,
    ) -> Result<Topic, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        ensure_course_accepts_operations(&course)?;
        let parent_id = parent_reference
            .map(|reference| {
                self.resolve_topic_for_course(course.id, reference).map(|topic| topic.id)
            })
            .transpose()?;
        let mut topic = Topic::new(
            course.id,
            name,
            slugify(name),
            parent_id,
            aliases,
            description.map(str::to_owned),
        )?;
        topic.slug = self.unique_topic_slug(&topic)?;
        self.ensure_topic_terms_unique(&topic, &[])?;
        self.repository.create_topic(&topic)?;
        Ok(topic)
    }

    /// Renomme une notion en conservant son ancien nom comme alias de compatibilité.
    pub fn rename_topic(
        &self,
        topic_reference: &str,
        name: &str,
        course_reference: Option<&str>,
    ) -> Result<Topic, AppError> {
        self.rename_topic_reporting(topic_reference, name, course_reference)
            .map(|(topic, _dropped)| topic)
    }

    /// Comme [`Self::rename_topic`], et rend aussi les alias que le plafond de 32 a fait
    /// tomber (les plus anciens d'abord), pour que l'appelant les signale.
    pub fn rename_topic_reporting(
        &self,
        topic_reference: &str,
        name: &str,
        course_reference: Option<&str>,
    ) -> Result<(Topic, Vec<String>), AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        ensure_course_accepts_operations(&course)?;
        let mut topic = self.resolve_topic_for_course(course.id, topic_reference)?;
        let mut renamed = topic.clone();
        renamed.name = name.to_owned();
        let dropped = topic.rename(name, self.unique_topic_slug(&renamed)?)?;
        self.ensure_topic_terms_unique(&topic, &[topic.id])?;
        self.repository.update_topic(&topic)?;
        Ok((topic, dropped))
    }

    /// Fusionne le topic source dans le topic cible en préservant aliases, tags et relations.
    pub fn merge_topics(
        &self,
        source_reference: &str,
        target_reference: &str,
        course_reference: Option<&str>,
    ) -> Result<Topic, AppError> {
        self.merge_topics_reporting(source_reference, target_reference, course_reference)
            .map(|(topic, _dropped)| topic)
    }

    /// Comme [`Self::merge_topics`], et rend aussi les alias que le plafond de 32 a fait
    /// tomber (les plus anciens d'abord), pour que l'appelant les signale.
    pub fn merge_topics_reporting(
        &self,
        source_reference: &str,
        target_reference: &str,
        course_reference: Option<&str>,
    ) -> Result<(Topic, Vec<String>), AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        ensure_course_accepts_operations(&course)?;
        let source = self.resolve_topic_for_course(course.id, source_reference)?;
        let target = self.resolve_topic_for_course(course.id, target_reference)?;
        let mut merged_target = target.clone();
        let dropped = merged_target.absorb_aliases_from(&source)?;
        self.ensure_topic_terms_unique(&merged_target, &[source.id, target.id])?;
        Ok((self.repository.merge_topics(source.id, target.id)?, dropped))
    }

    /// Ajoute une relation manuelle entre deux notions du même cours.
    pub fn relate_topics(
        &self,
        source_reference: &str,
        target_reference: &str,
        relation_kind: &str,
        course_reference: Option<&str>,
    ) -> Result<TopicRelation, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        ensure_course_accepts_operations(&course)?;
        let source = self.resolve_topic_for_course(course.id, source_reference)?;
        let target = self.resolve_topic_for_course(course.id, target_reference)?;
        let relation_kind = relation_kind.parse::<TopicRelationKind>()?;
        let relation = TopicRelation::new(
            source.id,
            target.id,
            relation_kind,
            TopicRelationOrigin::Manual,
            None,
        )?;
        self.repository.create_topic_relation(&relation)?;
        Ok(relation)
    }

    /// Retire une relation entre deux notions du même cours. Comme le retrait d'une
    /// association, c'est un nettoyage : il reste permis dans un cours archivé.
    pub fn unrelate_topics(
        &self,
        source_reference: &str,
        target_reference: &str,
        relation_kind: &str,
        course_reference: Option<&str>,
    ) -> Result<(), AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let source = self.resolve_topic_for_course(course.id, source_reference)?;
        let target = self.resolve_topic_for_course(course.id, target_reference)?;
        let relation_kind = relation_kind.parse::<TopicRelationKind>()?;
        match self.repository.delete_topic_relation(source.id, target.id, relation_kind) {
            Err(CoreError::NotFound { .. }) => Err(AppError::Refused(format!(
                "aucune relation « {} » de « {} » vers « {} » : la relation est orientée, \
                 l'ordre origine puis cible compte. `nemo topics relations <notion>` liste \
                 les relations existantes.",
                relation_kind.as_str(),
                source_reference.trim(),
                target_reference.trim(),
            ))),
            other => other.map_err(AppError::from),
        }
    }

    /// Ajoute un alias à une notion ; un alias déjà présent ne change rien.
    pub fn add_topic_alias(
        &self,
        topic_reference: &str,
        alias: &str,
        course_reference: Option<&str>,
    ) -> Result<Topic, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        ensure_course_accepts_operations(&course)?;
        let mut topic = self.resolve_topic_for_course(course.id, topic_reference)?;
        topic.add_alias(alias)?;
        self.ensure_topic_terms_unique(&topic, &[topic.id])?;
        self.repository.update_topic(&topic)?;
        Ok(topic)
    }

    /// Retire un alias d'une notion ; le nom et le slug ne se retirent pas.
    pub fn remove_topic_alias(
        &self,
        topic_reference: &str,
        alias: &str,
        course_reference: Option<&str>,
    ) -> Result<Topic, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        ensure_course_accepts_operations(&course)?;
        let mut topic = self.resolve_topic_for_course(course.id, topic_reference)?;
        if !topic.remove_alias(alias) {
            return Err(CoreError::NotFound {
                entity: "alias de la notion",
                reference: alias.trim().to_owned(),
            }
            .into());
        }
        self.repository.update_topic(&topic)?;
        Ok(topic)
    }

    /// Liste les relations entrantes et sortantes d'une notion.
    pub fn list_topic_relations(
        &self,
        topic_reference: &str,
        course_reference: Option<&str>,
    ) -> Result<Vec<TopicRelation>, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let topic = self.resolve_topic_for_course(course.id, topic_reference)?;
        Ok(self.repository.list_topic_relations(topic.id)?)
    }

    /// Cas d'usage typé de consultation des relations d'un topic.
    #[tracing::instrument(skip_all, fields(operation = "topics.list_topic_relations"))]
    pub fn list_topic_relations_use_case(
        &self,
        input: &crate::ListTopicRelationsInput,
    ) -> Result<ApplicationResult<Vec<TopicRelation>>, AppError> {
        self.list_topic_relations(&input.topic_reference, input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Associe manuellement une notion à une séance de son cours.
    pub fn attach_topic_to_session(
        &self,
        topic_reference: &str,
        session_reference: &str,
    ) -> Result<Topic, AppError> {
        let session = self.resolve_session(session_reference)?;
        self.ensure_operations_allowed(session.course_id)?;
        let topic = self.resolve_topic_for_course(session.course_id, topic_reference)?;
        self.repository.attach_topic_to_session(topic.id, session.id)?;
        Ok(topic)
    }

    /// Retire l'association d'une notion à une séance sans supprimer la notion.
    pub fn detach_topic_from_session(
        &self,
        topic_reference: &str,
        session_reference: &str,
    ) -> Result<Topic, AppError> {
        // Le retrait reste permis dans un cours archivé : c'est le nettoyage d'une
        // association existante, que la lecture seule ne doit pas empêcher.
        let session = self.resolve_session(session_reference)?;
        let topic = self.resolve_topic_for_course(session.course_id, topic_reference)?;
        match self.repository.detach_topic_from_session(topic.id, session.id) {
            Err(CoreError::NotFound { .. }) => Err(AppError::Refused(format!(
                "la notion « {} » n'est pas rattachée à la séance « {} » : il n'y a rien à retirer",
                topic.name, session.title
            ))),
            other => other.map(|()| topic).map_err(AppError::from),
        }
    }

    /// Associe manuellement une notion à une ressource de son cours.
    pub fn attach_topic_to_material(
        &self,
        topic_reference: &str,
        material_reference: &str,
    ) -> Result<Topic, AppError> {
        let material = self.resolve_material(material_reference)?;
        self.ensure_operations_allowed(material.course_id)?;
        let topic = self.resolve_topic_for_course(material.course_id, topic_reference)?;
        self.repository.attach_topic_to_material(topic.id, material.id)?;
        Ok(topic)
    }

    /// Retire l'association d'une notion à une ressource sans supprimer la notion.
    pub fn detach_topic_from_material(
        &self,
        topic_reference: &str,
        material_reference: &str,
    ) -> Result<Topic, AppError> {
        // Le retrait reste permis dans un cours archivé (voir `detach_topic_from_session`).
        let material = self.resolve_material(material_reference)?;
        let topic = self.resolve_topic_for_course(material.course_id, topic_reference)?;
        match self.repository.detach_topic_from_material(topic.id, material.id) {
            Err(CoreError::NotFound { .. }) => Err(AppError::Refused(format!(
                "la notion « {} » n'est pas rattachée à la ressource « {} » : il n'y a rien à retirer",
                topic.name, material.original_name
            ))),
            other => other.map(|()| topic).map_err(AppError::from),
        }
    }

    // ─── Wrappers typés — mutations topics ───────────────────────────────────

    /// Cas d'usage typé de création d'une notion dans la taxonomie d'un cours.
    #[tracing::instrument(skip_all, fields(operation = "topics.create_topic"))]
    pub fn create_topic_use_case(
        &self,
        input: &crate::CreateTopicInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.create_topic(
            &input.name,
            input.course_reference.as_deref(),
            input.parent_reference.as_deref(),
            input.aliases.clone(),
            input.description.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de renommage d'une notion.
    #[tracing::instrument(skip_all, fields(operation = "topics.rename_topic"))]
    pub fn rename_topic_use_case(
        &self,
        input: &crate::RenameTopicInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        let (topic, dropped) = self.rename_topic_reporting(
            &input.topic_reference,
            &input.name,
            input.course_reference.as_deref(),
        )?;
        Ok(with_dropped_aliases_warning(ApplicationResult::ok(topic), &dropped))
    }

    /// Cas d'usage typé de fusion de deux notions.
    #[tracing::instrument(skip_all, fields(operation = "topics.merge_topics"))]
    pub fn merge_topics_use_case(
        &self,
        input: &crate::MergeTopicsInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        let (topic, dropped) = self.merge_topics_reporting(
            &input.source_reference,
            &input.target_reference,
            input.course_reference.as_deref(),
        )?;
        Ok(with_dropped_aliases_warning(ApplicationResult::ok(topic), &dropped))
    }

    /// Cas d'usage typé de création d'une relation entre deux notions.
    #[tracing::instrument(skip_all, fields(operation = "topics.relate_topics"))]
    pub fn relate_topics_use_case(
        &self,
        input: &crate::RelateTopicsInput,
    ) -> Result<ApplicationResult<TopicRelation>, AppError> {
        self.relate_topics(
            &input.source_reference,
            &input.target_reference,
            input.relation_kind.as_str(),
            input.course_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de retrait d'une relation entre deux notions.
    #[tracing::instrument(skip_all, fields(operation = "topics.unrelate_topics"))]
    pub fn unrelate_topics_use_case(
        &self,
        input: &crate::UnrelateTopicsInput,
    ) -> Result<ApplicationResult<()>, AppError> {
        self.unrelate_topics(
            &input.source_reference,
            &input.target_reference,
            input.relation_kind.as_str(),
            input.course_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'ajout d'un alias de notion.
    #[tracing::instrument(skip_all, fields(operation = "topics.add_topic_alias"))]
    pub fn add_topic_alias_use_case(
        &self,
        input: &crate::AddTopicAliasInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.add_topic_alias(
            &input.topic_reference,
            &input.alias,
            input.course_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de retrait d'un alias de notion.
    #[tracing::instrument(skip_all, fields(operation = "topics.remove_topic_alias"))]
    pub fn remove_topic_alias_use_case(
        &self,
        input: &crate::RemoveTopicAliasInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.remove_topic_alias(
            &input.topic_reference,
            &input.alias,
            input.course_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'association d'une notion à une séance.
    #[tracing::instrument(skip_all, fields(operation = "topics.attach_topic_to_session"))]
    pub fn attach_topic_to_session_use_case(
        &self,
        input: &crate::AttachTopicToSessionInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.attach_topic_to_session(&input.topic_reference, &input.session_reference)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de retrait de l'association notion ↔ séance.
    #[tracing::instrument(skip_all, fields(operation = "topics.detach_topic_from_session"))]
    pub fn detach_topic_from_session_use_case(
        &self,
        input: &crate::DetachTopicFromSessionInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.detach_topic_from_session(&input.topic_reference, &input.session_reference)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'association d'une notion à une ressource.
    #[tracing::instrument(skip_all, fields(operation = "topics.attach_topic_to_material"))]
    pub fn attach_topic_to_material_use_case(
        &self,
        input: &crate::AttachTopicToMaterialInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.attach_topic_to_material(&input.topic_reference, &input.material_reference)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de retrait de l'association notion ↔ ressource.
    #[tracing::instrument(skip_all, fields(operation = "topics.detach_topic_from_material"))]
    pub fn detach_topic_from_material_use_case(
        &self,
        input: &crate::DetachTopicFromMaterialInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.detach_topic_from_material(&input.topic_reference, &input.material_reference)
            .map(ApplicationResult::ok)
    }
}

/// Ajoute à un résultat l'avertissement qui nomme les alias retirés par le plafond ;
/// sans alias retiré, le résultat reste inchangé.
fn with_dropped_aliases_warning(
    result: ApplicationResult<Topic>,
    dropped: &[String],
) -> ApplicationResult<Topic> {
    if dropped.is_empty() {
        return result;
    }
    let names = dropped.iter().map(|alias| format!("« {alias} »")).collect::<Vec<_>>().join(", ");
    let count = dropped.len();
    let removed = if count == 1 {
        format!("l'alias le plus ancien a été retiré : {names}")
    } else {
        format!("les {count} alias les plus anciens ont été retirés : {names}")
    };
    result.with_warning(format!(
        "la notion avait atteint le plafond de 32 alias ; {removed}. Pour en remettre un, retire \
         d'abord un autre alias avec `nemo topics alias remove <notion> <alias>`, puis ajoute-le \
         avec `nemo topics alias add <notion> <alias>`."
    ))
}
