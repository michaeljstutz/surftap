"use strict";

// The admin pages' only script: the CSP forbids inline scripts and handlers.
document.addEventListener("DOMContentLoaded", () => {
  const login = document.querySelector("[data-login]");
  if (login) signIn(login);

  const pairing = document.getElementById("pairing");
  if (pairing && ["waiting", "pending"].includes(pairing.dataset.state)) poll(pairing);

  const utcToggle = document.querySelector("[data-utc-toggle]");
  if (utcToggle) showLocalTimes(utcToggle);

  // Browsers offer the clipboard only over HTTPS or loopback.
  if (navigator.clipboard) {
    for (const button of document.querySelectorAll("button[data-copy]")) {
      button.hidden = false;
      button.addEventListener("click", async () => {
        try {
          await navigator.clipboard.writeText(
            document.querySelector(button.dataset.copy).textContent,
          );
          button.textContent = "Copied";
        } catch {
          button.textContent = "Copy failed";
        }
      });
    }
  }

  for (const form of document.querySelectorAll("form[data-confirm]")) {
    form.addEventListener("submit", (event) => {
      if (!confirm(form.dataset.confirm)) event.preventDefault();
    });
  }

  // Requests the browser may ask its user to approve can take minutes.
  for (const form of document.querySelectorAll("form[data-wait]")) {
    form.addEventListener("submit", (event) => {
      if (event.defaultPrevented) return;
      for (const button of form.querySelectorAll("button")) button.disabled = true;
      const note = document.createElement("p");
      note.className = "waiting";
      note.textContent = form.dataset.wait;
      form.after(note);
    });
  }
});

async function signIn(status) {
  const token = location.hash.slice(1);
  history.replaceState(null, "", location.pathname);
  if (!token) {
    status.textContent = "Open the link printed by `surftap admin` on the hub host.";
    return;
  }
  const response = await fetch("/admin/login", {
    method: "POST",
    body: new URLSearchParams({ token }),
  });
  if (response.ok) {
    location.replace("/admin");
    return;
  }
  status.textContent =
    response.status === 429
      ? "Too many failed sign-in attempts. Wait a minute, then run `surftap admin` again."
      : "This link is invalid, expired, or already used. Run `surftap admin` on the hub host for a new one.";
}

// Times arrive in UTC, so without this script the page still shows them.
function showLocalTimes(toggle) {
  const format = new Intl.DateTimeFormat(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
    timeZoneName: "short",
  });
  const times = Array.from(document.querySelectorAll("time"), (element) => ({
    element,
    utc: element.textContent,
    local: format.format(new Date(element.dateTime)),
  }));
  let zone = "utc";
  const switchZone = () => {
    zone = zone === "utc" ? "local" : "utc";
    for (const time of times) time.element.textContent = time[zone];
    toggle.textContent = zone === "utc" ? "Show local time" : "Show UTC";
  };
  toggle.addEventListener("click", switchZone);
  toggle.hidden = false;
  switchZone();
}

// Reloads the server-rendered page when the pairing session changes state.
function poll(pairing) {
  const url = `/admin/pairing/${pairing.dataset.session}/status`;
  setInterval(async () => {
    try {
      const response = await fetch(url);
      if (!response.ok) {
        location.reload();
        return;
      }
      const status = await response.json();
      if (status.state !== pairing.dataset.state) {
        location.reload();
        return;
      }
      const expires = document.getElementById("expires");
      if (expires) expires.textContent = status.expiresInSecs;
    } catch {
      // Hub unreachable; keep polling.
    }
  }, 1000);
}
