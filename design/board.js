/* SBOT design board — navigation, collapsible rail, web navigation drawer,
   Markdown copy affordances, and the small interactions the screens declare. */
(function () {
  "use strict";

  var reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  var sections = Array.prototype.slice.call(document.querySelectorAll(".screen[id]"));
  var tocLinks = Array.prototype.slice.call(document.querySelectorAll(".toc-link"));

  function scrollToId(id) {
    var target = document.getElementById(id);
    if (!target) return;
    target.scrollIntoView({ behavior: reduceMotion ? "auto" : "smooth", block: "start" });
    try {
      if (window.history && window.history.replaceState) {
        window.history.replaceState(null, "", "#" + id);
      }
    } catch (error) {
      /* A blocked URL update must not block board navigation. */
    }
    setCurrent(id);
  }

  function setCurrent(id) {
    tocLinks.forEach(function (link) {
      link.classList.toggle("is-current", link.getAttribute("data-spy") === id);
    });
  }

  document.addEventListener("click", function (event) {
    var trigger = event.target.closest("[data-goto]");
    var id = trigger && trigger.getAttribute("data-goto");
    if (!trigger || !id || !document.getElementById(id)) return;
    event.preventDefault();
    scrollToId(id);
  });

  tocLinks.forEach(function (link) {
    link.addEventListener("click", function (event) {
      event.preventDefault();
      scrollToId(link.getAttribute("data-spy"));
    });
  });

  var ticking = false;
  function updateSpy() {
    ticking = false;
    if (!sections.length) return;
    var mark = window.scrollY + 150;
    var current = sections[0];
    sections.forEach(function (section) {
      if (section.offsetTop <= mark) current = section;
    });
    setCurrent(current.id);
  }
  window.addEventListener("scroll", function () {
    if (ticking) return;
    ticking = true;
    window.requestAnimationFrame(updateSpy);
  }, { passive: true });
  updateSpy();

  /* Collapsible desktop rail — the same state across every desktop screen. */
  var railKey = "sbot-board-rail-collapsed";
  var railButtons = Array.prototype.slice.call(document.querySelectorAll(".rail-toggle"));
  var apps = Array.prototype.slice.call(document.querySelectorAll(".app"));

  function applyRail(collapsed) {
    apps.forEach(function (app) { app.classList.toggle("is-rail-collapsed", collapsed); });
    railButtons.forEach(function (button) {
      button.setAttribute("aria-expanded", String(!collapsed));
      button.setAttribute("aria-label", collapsed ? "展开导航" : "收起导航");
      button.setAttribute("title", collapsed ? "展开导航" : "收起导航");
    });
  }

  var railCollapsed = false;
  try {
    railCollapsed = window.localStorage.getItem(railKey) === "1";
  } catch (error) {
    railCollapsed = false;
  }
  applyRail(railCollapsed);

  railButtons.forEach(function (button) {
    button.addEventListener("click", function () {
      var collapsed = !(apps[0] && apps[0].classList.contains("is-rail-collapsed"));
      applyRail(collapsed);
      try {
        window.localStorage.setItem(railKey, collapsed ? "1" : "0");
      } catch (error) {
        /* Storage may be unavailable in a sandbox; the in-page state still works. */
      }
    });
  });

  /* Icon-only rail needs hover names. */
  document.querySelectorAll(".app .nav-item").forEach(function (item) {
    var label = item.querySelector("span:not(.nav-count)");
    var text = label && label.textContent.trim();
    if (text) item.setAttribute("title", text);
  });
  document.querySelectorAll(".app .ws-switch").forEach(function (button) {
    button.setAttribute("title", "切换工作区");
  });

  /* App-bar titles and drawer active state per web screen. */
  var titles = {
    "m-inbox": "收件箱",
    "m-approval": "审批",
    "m-task": "任务",
    "m-brief": "简报",
    "m-devices": "设备",
    "m-me": "我",
    "m-pairing": "配对"
  };
  var navMap = {
    "m-inbox": "m-inbox",
    "m-approval": "s-approvals",
    "m-task": "s-tasks",
    "m-brief": "m-inbox",
    "m-devices": "m-devices",
    "m-me": "s-settings",
    "m-pairing": "m-devices"
  };

  document.querySelectorAll(".screen[id]").forEach(function (screen) {
    var title = titles[screen.id];
    if (title) {
      screen.querySelectorAll("[data-appbar-title]").forEach(function (node) {
        node.textContent = title;
      });
    }
    var active = navMap[screen.id];
    if (active) {
      screen.querySelectorAll("[data-nav-for]").forEach(function (item) {
        item.classList.toggle("is-on", item.getAttribute("data-nav-for") === active);
      });
    }
  });

  /* Web navigation drawer. */
  document.querySelectorAll("[data-nav-open]").forEach(function (opener) {
    var viewport = opener.closest(".browser-viewport");
    if (!viewport) return;
    var drawer = viewport.querySelector("[data-nav-drawer]");
    var scrim = viewport.querySelector("[data-nav-scrim]");
    var closeButton = viewport.querySelector("[data-nav-close]");
    if (!drawer || !scrim) return;

    function open() {
      drawer.hidden = false;
      scrim.hidden = false;
      opener.setAttribute("aria-expanded", "true");
      if (closeButton) closeButton.focus();
    }

    function close(returnFocus) {
      drawer.hidden = true;
      scrim.hidden = true;
      opener.setAttribute("aria-expanded", "false");
      if (returnFocus) opener.focus();
    }

    opener.addEventListener("click", open);
    if (closeButton) closeButton.addEventListener("click", function () { close(true); });
    scrim.addEventListener("click", function () { close(true); });
    viewport.addEventListener("keydown", function (event) {
      if (drawer.hidden) return;
      if (event.key === "Escape") {
        close(true);
        return;
      }
      if (event.key !== "Tab") return;
      var focusable = drawer.querySelectorAll('a[href], button:not([disabled])');
      if (!focusable.length) return;
      var first = focusable[0];
      var last = focusable[focusable.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    });
    drawer.querySelectorAll(".m-drawer-item").forEach(function (item) {
      item.addEventListener("click", function () { close(false); });
    });
  });

  /* Six-digit confirmation / pairing inputs. */
  document.querySelectorAll("[data-code-input]").forEach(function (group) {
    var cells = Array.prototype.slice.call(group.querySelectorAll(".code-cell"));
    var scope = group.closest(".browser-viewport, .approval-detail") || document;
    var submit = scope.querySelector("[data-code-submit]");

    function sync() {
      if (!submit) return;
      var filled = cells.every(function (cell) { return cell.value.trim().length === 1; });
      submit.disabled = !filled;
    }

    function focusCell(index) {
      var cell = cells[Math.max(0, Math.min(cells.length - 1, index))];
      if (cell) cell.focus();
    }

    cells.forEach(function (cell, index) {
      cell.addEventListener("input", function () {
        var digit = cell.value.replace(/\D/g, "").slice(-1);
        cell.value = digit;
        if (digit) focusCell(index + 1);
        sync();
      });

      cell.addEventListener("keydown", function (event) {
        if (event.key === "Backspace" && !cell.value) {
          focusCell(index - 1);
        } else if (event.key === "ArrowLeft") {
          event.preventDefault();
          focusCell(index - 1);
        } else if (event.key === "ArrowRight") {
          event.preventDefault();
          focusCell(index + 1);
        }
      });

      cell.addEventListener("paste", function (event) {
        var text = (event.clipboardData || window.clipboardData).getData("text") || "";
        var digits = text.replace(/\D/g, "").slice(0, cells.length - index).split("");
        if (!digits.length) return;
        event.preventDefault();
        digits.forEach(function (digit, offset) {
          var target = cells[index + offset];
          if (target) target.value = digit;
        });
        focusCell(index + digits.length);
        sync();
      });
    });

    sync();
  });

  /* Do-not-disturb switch in 「我」. */
  document.querySelectorAll("[data-switch]").forEach(function (button) {
    button.addEventListener("click", function () {
      var on = button.getAttribute("aria-checked") === "true";
      button.setAttribute("aria-checked", String(!on));
      button.classList.toggle("is-on", !on);
    });
  });

  /* A conversation opens on its newest turn, where the Markdown report is. */
  document.querySelectorAll(".chat-scroll").forEach(function (scroll) {
    scroll.scrollTop = scroll.scrollHeight;
  });

  /* Copy buttons on Markdown code blocks. */
  document.querySelectorAll("[data-copy]").forEach(function (button) {
    button.addEventListener("click", function () {
      var block = button.closest(".code-block");
      var code = block && block.querySelector("code");
      if (!code) return;
      var original = button.textContent;
      var text = code.textContent || "";

      function flash(message) {
        button.textContent = message;
        window.setTimeout(function () { button.textContent = original; }, 1400);
      }

      function selectFallback() {
        try {
          var range = document.createRange();
          range.selectNodeContents(code);
          var selection = window.getSelection();
          selection.removeAllRanges();
          selection.addRange(range);
          flash("已选中");
        } catch (error) {
          flash("复制失败");
        }
      }

      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(function () { flash("已复制"); }).catch(selectFallback);
      } else {
        selectFallback();
      }
    });
  });
})();
