(() => {
  const status = document.querySelector("#status");
  const connection = document.querySelector("#connection");
  const quiz = document.querySelector("#quiz");
  const result = document.querySelector("#result");
  const answerForm = document.querySelector("#answer-form");
  const options = document.querySelector("#options");
  const submit = document.querySelector("#submit");
  const pass = document.querySelector("#pass");
  const feedback = document.querySelector("#feedback");
  const continueButton = document.querySelector("#continue");
  let token = new URLSearchParams(window.location.hash.slice(1)).get("token");
  let currentView = null;
  let questionStartedAt = 0;
  let locked = false;

  // Le fragment n'est jamais envoyé au serveur dans la requête HTTP.
  window.history.replaceState(null, "", window.location.pathname + window.location.search);

  function showError(message) {
    status.textContent = message;
    status.hidden = false;
    connection.textContent = "Hors ligne";
    connection.classList.add("offline");
    quiz.hidden = true;
  }

  async function api(path, options = {}) {
    const response = await fetch(path, {
      ...options,
      headers: {
        "Authorization": `Bearer ${token}`,
        ...(options.body ? { "Content-Type": "application/json" } : {}),
        ...(options.headers || {}),
      },
      cache: "no-store",
    });
    const body = await response.json().catch(() => ({}));
    if (!response.ok) {
      throw new Error(body.error || "La requête a échoué.");
    }
    return body;
  }

  function updateProgress(view) {
    const current = Math.min(view.answered_count + 1, view.question_count);
    document.querySelector("#progress-label").textContent = `Question ${current} sur ${view.question_count}`;
    document.querySelector("#progress-count").textContent = `${view.answered_count} / ${view.question_count}`;
    document.querySelector("#progress-bar").value = (view.answered_count / Math.max(view.question_count, 1)) * 100;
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
        ? `${score.correct_count} bonne(s) réponse(s) sur ${score.total_count} · ${score.percentage.toFixed(1)} %`
        : "Session enregistrée.";
      return;
    }

    result.hidden = true;
    quiz.hidden = false;
    feedback.hidden = true;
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

  async function load() {
    if (!token) {
      showError("Jeton absent. Ouvre le lien complet fourni par Nemo ou scanne son QR code.");
      return;
    }
    try {
      render(await api("/api/quiz"));
    } catch (error) {
      showError(error.message);
    }
  }

  async function sendAnswer(selected) {
    if (locked || !currentView) return;
    const question = currentView.questions[currentView.current_index];
    if (!question) return;
    locked = true;
    submit.disabled = true;
    pass.disabled = true;
    try {
      const feedbackResult = await api("/api/answer", {
        method: "POST",
        body: JSON.stringify({
          question_id: question.id,
          option_ids: selected,
          elapsed_ms: Math.max(0, Math.round(performance.now() - questionStartedAt)),
        }),
      });
      document.querySelector("#feedback-title").textContent = selected.length === 0
        ? "Question passée"
        : feedbackResult.is_correct ? "Bonne réponse" : "Réponse incorrecte";
      document.querySelector("#feedback-explanation").textContent = feedbackResult.explanation;
      feedback.hidden = false;
      if (feedbackResult.completed && feedbackResult.score) {
        document.querySelector("#feedback-explanation").textContent += ` · Score : ${feedbackResult.score.correct_count}/${feedbackResult.score.total_count} (${feedbackResult.score.percentage.toFixed(1)} %).`;
      }
      if (feedbackResult.completed) {
        quiz.hidden = true;
        result.hidden = false;
        document.querySelector("#score").textContent = feedbackResult.score
          ? `${feedbackResult.score.correct_count} bonne(s) réponse(s) sur ${feedbackResult.score.total_count} · ${feedbackResult.score.percentage.toFixed(1)} %`
          : "Session enregistrée.";
        return;
      }
      continueButton.textContent = "Question suivante";
      continueButton.dataset.completed = "false";
    } catch (error) {
      showError(error.message);
      locked = false;
    }
  }

  answerForm.addEventListener("submit", (event) => {
    event.preventDefault();
    const selected = [...options.querySelectorAll("input:checked")].map((input) => input.value);
    if (selected.length === 0) {
      status.textContent = "Choisis une réponse ou utilise le bouton Passer.";
      status.hidden = false;
      return;
    }
    sendAnswer(selected);
  });

  pass.addEventListener("click", () => sendAnswer([]));
  continueButton.addEventListener("click", async () => {
    if (continueButton.dataset.completed === "true") {
      try {
        render(await api("/api/quiz"));
      } catch (error) {
        showError(error.message);
      }
      return;
    }
    try {
      render(await api("/api/quiz"));
    } catch (error) {
      showError(error.message);
    }
  });

  load();
})();
