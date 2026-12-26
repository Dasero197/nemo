(() => {
  const status = document.querySelector("#status");
  const statusText = document.querySelector("#status-text");
  const retry = document.querySelector("#retry");
  const connection = document.querySelector("#connection");
  const quiz = document.querySelector("#quiz");
  const result = document.querySelector("#result");
  const answerForm = document.querySelector("#answer-form");
  const options = document.querySelector("#options");
  const submit = document.querySelector("#submit");
  const pass = document.querySelector("#pass");
  const feedback = document.querySelector("#feedback");
  const continueButton = document.querySelector("#continue");
  const TOKEN_KEY = "nemo-quiz-token";
  let token = new URLSearchParams(window.location.hash.slice(1)).get("token");
  let currentView = null;
  let questionStartedAt = 0;
  let locked = false;
  let answerSent = false;

  // Le fragment n'est jamais envoyé au serveur dans la requête HTTP. Le jeton reste
  // dans le stockage de session de cet onglet (jamais dans l'URL ni l'historique),
  // pour qu'un rechargement de la page n'oblige pas à rescanner le QR code.
  try {
    if (token) window.sessionStorage.setItem(TOKEN_KEY, token);
    else token = window.sessionStorage.getItem(TOKEN_KEY);
  } catch (_) {}
  window.history.replaceState(null, "", window.location.pathname + window.location.search);

  // Même présentation que le terminal : virgule décimale, deux décimales, espace
  // insécable avant « % ».
  function formatPercent(value) {
    return `${value.toFixed(2).replace(".", ",")}\u00a0%`;
  }

  function scoreText(score) {
    const noun = score.correct_count > 1 ? "bonnes réponses" : "bonne réponse";
    return `${score.correct_count} ${noun} sur ${score.total_count} · ${formatPercent(score.percentage)}`;
  }

  function setStatus(message, canRetry) {
    statusText.textContent = message;
    retry.hidden = !canRetry;
    status.hidden = false;
  }

  function showError(message) {
    setStatus(message, false);
    connection.textContent = "Hors ligne";
    connection.classList.add("offline");
    quiz.hidden = true;
  }

  async function api(path, options = {}) {
    let response;
    try {
      response = await fetch(path, {
        ...options,
        headers: {
          "Authorization": `Bearer ${token}`,
          ...(options.body ? { "Content-Type": "application/json" } : {}),
          ...(options.headers || {}),
        },
        cache: "no-store",
      });
    } catch (_) {
      // Après l'envoi d'une réponse, la perte de la réponse HTTP ne dit pas si elle a
      // été enregistrée : après la dernière question, Nemo s'arrête aussitôt et ne
      // répond plus, alors que le quiz est terminé et noté dans le terminal.
      const lost = new Error(answerSent
        ? "Connexion perdue avec Nemo. Ta dernière réponse a peut-être été enregistrée : si c'était la dernière question, le quiz est terminé et le score est affiché dans le terminal Nemo. Sinon, vérifie que ton téléphone et l'ordinateur sont sur le même réseau, puis réessaie."
        : "Connexion perdue avec Nemo. Vérifie que ton téléphone et l'ordinateur sont sur le même réseau, puis réessaie.");
      lost.network = true;
      throw lost;
    }
    // Toute réponse HTTP prouve que Nemo répond encore : plus de doute sur l'envoi.
    answerSent = false;
    const body = await response.json().catch(() => ({}));
    if (!response.ok) {
      const failure = new Error(body.error || "La requête a échoué.");
      failure.httpStatus = response.status;
      throw failure;
    }
    return body;
  }

  function updateProgress(view) {
    const current = Math.min(view.answered_count + 1, view.question_count);
    document.querySelector("#progress-label").textContent = `Question ${current} sur ${view.question_count}`;
    document.querySelector("#progress-count").textContent = `${view.answered_count} / ${view.question_count}`;
    document.querySelector("#progress-bar").value = (view.answered_count / Math.max(view.question_count, 1)) * 100;
  }

  // Après la réponse : les bonnes options sont marquées, un choix erroné aussi, et les
  // cases sont figées pour que la correction ne puisse plus être modifiée.
  function revealCorrectOptions(correctIds, selected) {
    options.querySelectorAll(".option").forEach((label) => {
      const input = label.querySelector("input");
      const isCorrect = correctIds.includes(input.value);
      const wasSelected = selected.includes(input.value);
      input.disabled = true;
      label.classList.toggle("correct", isCorrect);
      label.classList.toggle("incorrect", wasSelected && !isCorrect);
      const mark = label.querySelector(".mark");
      if (mark) mark.remove();
      if (isCorrect || (wasSelected && !isCorrect)) {
        const badge = document.createElement("strong");
        badge.className = "mark";
        badge.textContent = isCorrect ? "Bonne réponse" : "Réponse erronée";
        label.append(badge);
      }
    });
  }

  function render(view) {
    currentView = view;
    status.hidden = true;
    connection.textContent = "Connecté";
    connection.classList.remove("offline");
    if (view.completed) {
      quiz.hidden = true;
      result.hidden = false;
      const score = view.score;
      document.querySelector("#score").textContent = score
        ? scoreText(score)
        : "Session enregistrée.";
      return;
    }

    result.hidden = true;
    quiz.hidden = false;
    feedback.hidden = true;
    continueButton.hidden = false;
    updateProgress(view);
    const question = view.questions[view.current_index];
    if (!question) {
      showError("Aucune question disponible dans cette session.");
      return;
    }
    document.querySelector("#question-type").textContent = question.question_type === "multi_select"
      ? "PLUSIEURS RÉPONSES POSSIBLES"
      : question.question_type === "true_false" ? "VRAI OU FAUX" : "UNE SEULE RÉPONSE";
    document.querySelector("#prompt").textContent = question.prompt;
    options.replaceChildren();
    question.options.forEach((option) => {
      const label = document.createElement("label");
      label.className = "option";
      const input = document.createElement("input");
      input.type = question.question_type === "multi_select" ? "checkbox" : "radio";
      input.name = "answer";
      input.value = option.key;
      const text = document.createElement("span");
      text.textContent = option.text;
      label.append(input, text);
      options.append(label);
    });
    submit.disabled = false;
    pass.disabled = false;
    locked = false;
    questionStartedAt = performance.now();
  }

  // Coupure réseau : le quiz reste affiché et un bouton permet de relire l'état.
  // Réponse déjà enregistrée ou session terminée (409) : on relit l'état au lieu
  // de tout masquer, la session peut très bien continuer.
  async function handleFailure(error) {
    if (error.network) {
      connection.textContent = "Hors ligne";
      connection.classList.add("offline");
      setStatus(error.message, true);
      return;
    }
    if (error.httpStatus === 409) {
      try {
        render(await api("/api/quiz"));
        setStatus(error.message, false);
        return;
      } catch (reload) {
        if (reload.network) {
          connection.textContent = "Hors ligne";
          connection.classList.add("offline");
          setStatus(reload.message, true);
          return;
        }
        showError(reload.message);
        return;
      }
    }
    showError(error.message);
  }

  async function load() {
    if (!token) {
      showError("Jeton absent. Ouvre le lien complet fourni par Nemo ou scanne son QR code.");
      return;
    }
    try {
      render(await api("/api/quiz"));
    } catch (error) {
      await handleFailure(error);
    }
  }

  async function sendAnswer(selected) {
    if (locked || !currentView) return;
    const question = currentView.questions[currentView.current_index];
    if (!question) return;
    locked = true;
    submit.disabled = true;
    pass.disabled = true;
    status.hidden = true;
    answerSent = true;
    try {
      const feedbackResult = await api("/api/answer", {
        method: "POST",
        body: JSON.stringify({
          question_id: question.id,
          option_ids: selected,
          elapsed_ms: Math.max(0, Math.round(performance.now() - questionStartedAt)),
        }),
      });
      connection.textContent = "Connecté";
      connection.classList.remove("offline");
      document.querySelector("#feedback-title").textContent = selected.length === 0
        ? "Question passée"
        : feedbackResult.is_correct ? "Bonne réponse" : "Réponse incorrecte";
      document.querySelector("#feedback-explanation").textContent = feedbackResult.explanation;
      revealCorrectOptions(feedbackResult.correct_option_ids || [], selected);
      feedback.hidden = false;
      if (feedbackResult.completed && feedbackResult.score) {
        document.querySelector("#feedback-explanation").textContent += ` · Score : ${feedbackResult.score.correct_count}/${feedbackResult.score.total_count} (${formatPercent(feedbackResult.score.percentage)}).`;
      }
      if (feedbackResult.completed) {
        // La correction de la dernière question reste lisible au-dessus du score.
        continueButton.hidden = true;
        result.hidden = false;
        document.querySelector("#score").textContent = feedbackResult.score
          ? scoreText(feedbackResult.score)
          : "Session enregistrée.";
        return;
      }
      continueButton.textContent = "Question suivante";
      continueButton.dataset.completed = "false";
    } catch (error) {
      locked = false;
      submit.disabled = false;
      pass.disabled = false;
      await handleFailure(error);
    }
  }

  answerForm.addEventListener("submit", (event) => {
    event.preventDefault();
    const selected = [...options.querySelectorAll("input:checked")].map((input) => input.value);
    if (selected.length === 0) {
      setStatus("Choisis une réponse ou utilise le bouton Passer.", false);
      return;
    }
    sendAnswer(selected);
  });

  pass.addEventListener("click", () => sendAnswer([]));
  continueButton.addEventListener("click", load);
  retry.addEventListener("click", load);

  load();
})();
