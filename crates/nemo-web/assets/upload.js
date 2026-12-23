(() => {
  const fileInput = document.querySelector("#file");
  const fileName = document.querySelector("#file-name");
  const status = document.querySelector("#status");
  const progressArea = document.querySelector("#progress-area");
  const progress = document.querySelector("#progress");
  const progressLabel = document.querySelector("#progress-label");
  const closePage = document.querySelector("#close-page");
  const TOKEN_KEY = "nemo-upload-token";
  let token = new URLSearchParams(window.location.hash.slice(1)).get("token");

  // Le jeton quitte l'URL et l'historique mais reste dans le stockage de session de
  // cet onglet : un rechargement (fréquent sur téléphone) ne perd pas le lien.
  try {
    if (token) window.sessionStorage.setItem(TOKEN_KEY, token);
    else token = window.sessionStorage.getItem(TOKEN_KEY);
  } catch (_) {}
  window.history.replaceState(null, "", window.location.pathname);

  function fail(message) {
    status.textContent = message;
    status.classList.add("error");
    status.classList.remove("success");
    // Vider la valeur permet de choisir de nouveau le même fichier : sans cela,
    // le navigateur n'émet pas l'événement « change » et rien ne part.
    fileInput.value = "";
    fileName.textContent = "Aucun fichier sélectionné";
    fileInput.disabled = false;
  }

  closePage.addEventListener("click", () => window.close());

  fileInput.addEventListener("change", () => {
    const file = fileInput.files && fileInput.files[0];
    if (!file) return;
    if (!token) {
      fail("Lien incomplet. Relance `nemo ingest add --upload --source <type>` dans Nemo pour obtenir un nouveau lien.");
      return;
    }

    fileInput.disabled = true;
    fileName.textContent = file.name;
    status.textContent = "Envoi vers Nemo en cours…";
    status.classList.remove("error");
    progressArea.hidden = false;
    progress.value = 0;

    const request = new XMLHttpRequest();
    request.open("POST", "/upload");
    request.setRequestHeader("Authorization", `Bearer ${token}`);
    request.setRequestHeader("X-Nemo-Filename", encodeURIComponent(file.name));
    request.upload.addEventListener("progress", (event) => {
      if (!event.lengthComputable) return;
      const percent = Math.floor((event.loaded / event.total) * 100);
      progress.value = percent;
      progressLabel.textContent = `${percent} % · ${formatBytes(event.loaded)} / ${formatBytes(event.total)}`;
    });
    request.addEventListener("load", () => {
      if (request.status !== 201) {
        let message = "L’envoi a échoué. Vérifie le réseau et choisis de nouveau le fichier ; si rien ne répond, la commande Nemo s’est arrêtée ou le lien a expiré : relance `nemo ingest add --upload --source <type>`.";
        try {
          const response = JSON.parse(request.responseText);
          if (response.error) message = response.error;
        } catch {}
        fail(message);
        return;
      }

      progress.value = 100;
      progressLabel.textContent = "100 % · transfert terminé";
      status.textContent = "Fichier reçu. Retourne dans le terminal Nemo.";
      status.classList.add("success");
      window.close();
      window.setTimeout(() => {
        if (!document.hidden) {
          status.textContent = "Transfert terminé. Ce navigateur ne peut pas fermer cette page automatiquement ; ferme cet onglet.";
          closePage.hidden = false;
        }
      }, 400);
    });
    request.addEventListener("error", () => {
      fail("Connexion interrompue. Choisis de nouveau le fichier pour réessayer avec ce lien ; si rien ne répond, la commande Nemo s’est arrêtée ou le lien a expiré : relance `nemo ingest add --upload --source <type>`.");
    });
    request.send(file);
  });

  function formatBytes(value) {
    if (value < 1024) return `${value} o`;
    const units = ["Kio", "Mio", "Gio"];
    let size = value / 1024;
    let unit = units[0];
    for (let index = 1; size >= 1024 && index < units.length; index += 1) {
      size /= 1024;
      unit = units[index];
    }
    return `${size.toFixed(1).replace(".", ",")} ${unit}`;
  }
})();
