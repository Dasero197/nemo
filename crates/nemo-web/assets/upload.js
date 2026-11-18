(() => {
  const fileInput = document.querySelector("#file");
  const fileName = document.querySelector("#file-name");
  const status = document.querySelector("#status");
  const progressArea = document.querySelector("#progress-area");
  const progress = document.querySelector("#progress");
  const progressLabel = document.querySelector("#progress-label");
  const closePage = document.querySelector("#close-page");
  const token = new URLSearchParams(window.location.hash.slice(1)).get("token");

  window.history.replaceState(null, "", window.location.pathname);

  function fail(message) {
    status.textContent = message;
    status.classList.add("error");
    fileInput.disabled = false;
  }

  closePage.addEventListener("click", () => window.close());

  fileInput.addEventListener("change", () => {
    const file = fileInput.files && fileInput.files[0];
    if (!file) return;
    if (!token) {
      fail("Lien incomplet. Relance la commande d’import dans Nemo.");
      return;
    }

    fileInput.disabled = true;
    fileName.textContent = file.name;
    status.textContent = "Envoi vers Nemo en cours…";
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
        let message = "L’envoi a échoué. Vérifie le réseau et relance l’import dans Nemo.";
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
      fail("Connexion interrompue. Relance l’import dans Nemo pour obtenir un nouveau lien.");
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
    return `${size.toFixed(1)} ${unit}`;
  }
})();
