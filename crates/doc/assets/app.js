/* Seal documentation interactions: navigation, search, theme, and copy. */
(function () {
  "use strict";

  var root = document.documentElement;
  var themeButton = document.getElementById("theme-toggle");
  var navButton = document.getElementById("nav-toggle");
  var backdrop = document.getElementById("sidebar-backdrop");
  var body = document.body;

  function applyTheme(theme) {
    root.setAttribute("data-theme", theme);
    if (themeButton) {
      themeButton.setAttribute(
        "aria-label",
        theme === "dark" ? "Switch to light theme" : "Switch to dark theme"
      );
      themeButton.textContent = theme === "dark" ? "☀" : "◐";
    }
  }

  var savedTheme = null;
  try {
    savedTheme = window.localStorage.getItem("seal-doc-theme");
  } catch (_) {
    savedTheme = null;
  }
  if (savedTheme !== "light" && savedTheme !== "dark") {
    savedTheme = null;
  }
  var initialTheme =
    savedTheme ||
    (window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches
      ? "dark"
      : "light");
  applyTheme(initialTheme);

  if (themeButton) {
    themeButton.addEventListener("click", function () {
      var next = root.getAttribute("data-theme") === "dark" ? "light" : "dark";
      applyTheme(next);
      try {
        window.localStorage.setItem("seal-doc-theme", next);
      } catch (_) {
        /* Storage can be disabled; the theme still applies to this page. */
      }
    });
  }

  function closeNavigation() {
    body.classList.remove("nav-open");
    if (navButton) {
      navButton.setAttribute("aria-expanded", "false");
    }
  }

  if (navButton) {
    navButton.addEventListener("click", function () {
      var open = !body.classList.contains("nav-open");
      body.classList.toggle("nav-open", open);
      navButton.setAttribute("aria-expanded", open ? "true" : "false");
    });
  }

  if (backdrop) {
    backdrop.addEventListener("click", closeNavigation);
  }

  /* Copy buttons for signatures and fenced code blocks. */
  function copyText(text, done) {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(done, function () {
        fallbackCopy(text, done);
      });
      return;
    }
    fallbackCopy(text, done);
  }

  function fallbackCopy(text, done) {
    var area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    try {
      document.execCommand("copy");
    } catch (_) {
      /* Selection remains possible when the browser blocks copying. */
    }
    document.body.removeChild(area);
    done();
  }

  var copyButtons = document.querySelectorAll("[data-copy-code]");
  copyButtons.forEach(function (button) {
    button.addEventListener("click", function () {
      var block = button.closest(".code-block");
      var code = block ? block.querySelector("pre code") : null;
      if (!code) {
        return;
      }
      copyText(code.textContent || "", function () {
        var old = button.textContent;
        button.textContent = "Copied";
        button.classList.add("is-copied");
        window.setTimeout(function () {
          button.textContent = old;
          button.classList.remove("is-copied");
        }, 1400);
      });
    });
  });

  /* Client-side search over the generated search-index.js data. */
  var input = document.getElementById("doc-search");
  var panel = document.getElementById("search-results");
  var data =
    window.SEAL_DOC_SEARCH && Array.isArray(window.SEAL_DOC_SEARCH.entries)
      ? window.SEAL_DOC_SEARCH.entries
      : [];
  var activeIndex = -1;
  var currentResults = [];

  function closeSearch() {
    if (panel) {
      panel.classList.remove("is-open");
    }
    activeIndex = -1;
    if (input) {
      input.setAttribute("aria-expanded", "false");
    }
  }

  function renderResults(query) {
    if (!panel) {
      return;
    }
    activeIndex = -1;
    panel.textContent = "";
    var needle = query.trim().toLowerCase();
    currentResults = [];
    if (!needle) {
      closeSearch();
      return;
    }
    currentResults = data
      .filter(function (entry) {
        var haystack = [entry.title, entry.module, entry.kind, entry.text || ""]
          .join(" ")
          .toLowerCase();
        return haystack.indexOf(needle) !== -1;
      })
      .slice(0, 24);
    if (currentResults.length === 0) {
      var empty = document.createElement("p");
      empty.className = "search-empty";
      empty.textContent = "No matching items.";
      panel.appendChild(empty);
    } else {
      currentResults.forEach(function (entry, index) {
        var link = document.createElement("a");
        link.className = "search-result";
        link.href = entry.url;
        link.setAttribute("role", "option");
        link.dataset.index = String(index);
        var title = document.createElement("span");
        title.className = "search-result-title";
        title.textContent = entry.title;
        var kind = document.createElement("span");
        kind.className = "kind";
        kind.textContent = entry.kind;
        var module = document.createElement("span");
        module.className = "search-result-module";
        module.textContent = entry.module;
        link.appendChild(title);
        link.appendChild(kind);
        link.appendChild(module);
        link.addEventListener("click", closeSearch);
        panel.appendChild(link);
      });
    }
    panel.classList.add("is-open");
    input.setAttribute("aria-expanded", "true");
  }

  function highlightResult() {
    if (!panel) {
      return;
    }
    var links = panel.querySelectorAll(".search-result");
    links.forEach(function (link, index) {
      link.classList.toggle("is-active", index === activeIndex);
      if (index === activeIndex) {
        link.scrollIntoView({ block: "nearest" });
      }
    });
  }

  if (input && panel) {
    input.addEventListener("input", function () {
      renderResults(input.value);
    });
    input.addEventListener("focus", function () {
      if (input.value.trim()) {
        renderResults(input.value);
      }
    });
    input.addEventListener("keydown", function (event) {
      var links = panel.querySelectorAll(".search-result");
      if (event.key === "Escape") {
        closeSearch();
        input.blur();
        return;
      }
      if (event.key === "ArrowDown" && links.length > 0) {
        event.preventDefault();
        activeIndex = (activeIndex + 1) % links.length;
        highlightResult();
      } else if (event.key === "ArrowUp" && links.length > 0) {
        event.preventDefault();
        activeIndex = (activeIndex - 1 + links.length) % links.length;
        highlightResult();
      } else if (event.key === "Enter" && links.length > 0) {
        event.preventDefault();
        var target =
          activeIndex >= 0 && links[activeIndex]
            ? links[activeIndex]
            : links[0];
        window.location.href = target.href;
      }
    });
  }

  document.addEventListener("click", function (event) {
    if (!panel || !input) {
      return;
    }
    if (!panel.contains(event.target) && event.target !== input) {
      closeSearch();
    }
  });

  document.addEventListener("keydown", function (event) {
    if (event.key === "Escape") {
      closeNavigation();
      closeSearch();
      return;
    }
    var target = event.target;
    var typing =
      target &&
      (target.tagName === "INPUT" ||
        target.tagName === "TEXTAREA" ||
        target.isContentEditable);
    if (event.key === "/" && !typing && input) {
      event.preventDefault();
      input.focus();
      input.select();
    }
  });
})();
