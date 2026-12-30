const listElement = document.querySelector("#file-list");
const countElement = document.querySelector("#file-count");
const totalSizeElement = document.querySelector("#total-size");
const emptyElement = document.querySelector("#empty-state");
const errorElement = document.querySelector("#error-state");
const searchInput = document.querySelector("#search-input");
const refreshButton = document.querySelector("#refresh-button");
const manageLink = document.querySelector("#manage-link");
const receiveInput = document.querySelector("#receive-input");
const receiveDropZone = document.querySelector("#receive-drop-zone");
const receiveSelection = document.querySelector("#receive-selection");
const receiveButton = document.querySelector("#receive-button");
const receiveStatus = document.querySelector("#receive-status");
const sharedTextInput = document.querySelector("#shared-text-input");
const publishTextButton = document.querySelector("#publish-text-button");
const sharedTextCount = document.querySelector("#shared-text-count");
const sharedTextList = document.querySelector("#shared-text-list");
const sharedTextEmpty = document.querySelector("#shared-text-empty");
const textCharCount = document.querySelector("#text-char-count");
const textStatus = document.querySelector("#text-status");
const maxUploadBytes = Number(document.body.dataset.uploadLimit) || 1024 * 1024 * 1024;
let allFiles = [];
let incomingFiles = [];

function formatSize(bytes) {
  if (bytes < 1024) return bytes + " B";
  const units = ["KB", "MB", "GB", "TB"];
  let size = bytes / 1024;
  let unitIndex = 0;
  while (size >= 1024 && unitIndex < units.length - 1) {
    size /= 1024;
    unitIndex += 1;
  }
  return size.toFixed(size >= 100 ? 0 : 1) + " " + units[unitIndex];
}

function createFileRow(file) {
  const row = document.createElement("article");
  row.className = "file-row";

  const icon = document.createElement("span");
  icon.className = "file-icon";
  icon.setAttribute("aria-hidden", "true");
  icon.textContent = "▤";

  const details = document.createElement("div");
  details.className = "file-details";
  const name = document.createElement("div");
  name.className = "file-name";
  name.textContent = file.name;
  const meta = document.createElement("div");
  meta.className = "file-meta";
  meta.textContent = formatSize(file.bytes) + " · 更新于 " + new Date(file.updatedAt).toLocaleString();
  details.append(name, meta);

  const download = document.createElement("a");
  download.className = "download-button";
  download.href = file.url;
  download.setAttribute("aria-label", "下载 " + file.name);
  download.innerHTML = '<span>下载</span><span aria-hidden="true">↓</span>';

  row.append(icon, details, download);
  return row;
}

function renderFiles() {
  const query = searchInput.value.trim().toLocaleLowerCase();
  const visibleFiles = allFiles.filter((file) => file.name.toLocaleLowerCase().includes(query));
  listElement.replaceChildren(...visibleFiles.map(createFileRow));
  countElement.textContent = allFiles.length + " 个文件";
  totalSizeElement.textContent = allFiles.length
    ? "共 " + formatSize(allFiles.reduce((total, file) => total + file.bytes, 0))
    : "";
  emptyElement.hidden = allFiles.length !== 0;
  errorElement.hidden = true;
}

async function loadFiles() {
  refreshButton.disabled = true;
  refreshButton.classList.add("is-spinning");
  try {
    const response = await fetch("/api/files", { cache: "no-store" });
    if (!response.ok) throw new Error("暂时无法读取文件清单。");
    const result = await response.json();
    allFiles = result.files;
    renderFiles();
  } catch (error) {
    listElement.replaceChildren();
    emptyElement.hidden = true;
    errorElement.textContent = error.message || "暂时无法读取文件清单，请刷新页面重试。";
    errorElement.hidden = false;
    countElement.textContent = "读取失败";
  } finally {
    refreshButton.disabled = false;
    refreshButton.classList.remove("is-spinning");
  }
}

function setIncomingFiles(files) {
  incomingFiles = Array.from(files || []);
  receiveButton.disabled = incomingFiles.length === 0;
  receiveSelection.textContent = incomingFiles.length
    ? incomingFiles.length + " 个文件已选择 · " +
      formatSize(incomingFiles.reduce((total, file) => total + file.size, 0))
    : "尚未选择文件";
  receiveStatus.hidden = true;
}

function showReceiveStatus(message, isError = false) {
  receiveStatus.textContent = message;
  receiveStatus.classList.toggle("notice-error", isError);
  receiveStatus.hidden = false;
}

async function sendFilesToHost() {
  if (!incomingFiles.length || receiveButton.disabled) return;
  receiveButton.disabled = true;
  receiveInput.disabled = true;
  let sentCount = 0;
  const failures = [];
  const renamed = [];

  for (let index = 0; index < incomingFiles.length; index += 1) {
    const file = incomingFiles[index];
    if (file.size > maxUploadBytes) {
      failures.push(file.name + "：超过 " + formatSize(maxUploadBytes) + " 限制");
      continue;
    }

    showReceiveStatus("正在发送 " + (index + 1) + " / " + incomingFiles.length + "：" + file.name);
    try {
      const response = await fetch("/api/inbox?name=" + encodeURIComponent(file.name), {
        method: "PUT",
        headers: { "Content-Type": "application/octet-stream" },
        body: file,
      });
      const result = await response.json();
      if (!response.ok) throw new Error(result.error || "发送失败。");
      if (result.name && result.name !== file.name) renamed.push(result.name);
      sentCount += 1;
    } catch (error) {
      failures.push(file.name + "：" + (error.message || "发送失败"));
    }
  }

  receiveInput.disabled = false;
  setIncomingFiles([]);
  receiveInput.value = "";
  const saved = renamed.length ? " 主机另存为 " + renamed.join("、") + "。" : "";
  if (failures.length) {
    showReceiveStatus(
      (sentCount ? "已发送 " + sentCount + " 个文件。 " : "") + failures.join("；") + saved,
      true,
    );
  } else {
    showReceiveStatus("已发送 " + sentCount + " 个文件到主机收件箱。" + saved);
  }
}

function showTextStatus(message, isError = false) {
  textStatus.textContent = message;
  textStatus.classList.toggle("notice-error", isError);
  textStatus.hidden = false;
}

async function copyText(text, button) {
  let copied = false;
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      copied = true;
    }
  } catch {
    copied = false;
  }

  if (!copied) {
    const temporaryInput = document.createElement("textarea");
    temporaryInput.value = text;
    temporaryInput.setAttribute("readonly", "");
    temporaryInput.style.position = "fixed";
    temporaryInput.style.opacity = "0";
    document.body.append(temporaryInput);
    temporaryInput.select();
    try {
      copied = document.execCommand("copy");
    } catch {
      copied = false;
    }
    temporaryInput.remove();
  }

  if (!copied) {
    window.prompt("请复制这段文字", text);
    return;
  }
  const originalLabel = button.textContent;
  button.textContent = "已复制";
  window.setTimeout(() => {
    button.textContent = originalLabel;
  }, 1500);
}

function createSharedTextCard(entry) {
  const card = document.createElement("article");
  card.className = "text-entry";

  const header = document.createElement("div");
  header.className = "text-entry-header";
  const timestamp = document.createElement("span");
  timestamp.textContent = new Date(entry.createdAt).toLocaleString();
  const copyButton = document.createElement("button");
  copyButton.type = "button";
  copyButton.className = "copy-text-button";
  copyButton.textContent = "复制";
  copyButton.addEventListener("click", () => copyText(entry.text, copyButton));
  header.append(timestamp, copyButton);

  const content = document.createElement("pre");
  content.className = "text-entry-content";
  content.textContent = entry.text;
  card.append(header, content);
  return card;
}

async function loadSharedTexts() {
  try {
    const response = await fetch("/api/texts", { cache: "no-store" });
    if (!response.ok) throw new Error("暂时无法读取共享文字。");
    const result = await response.json();
    sharedTextList.replaceChildren(...result.texts.map(createSharedTextCard));
    sharedTextCount.textContent = result.texts.length + " 条";
    sharedTextEmpty.hidden = result.texts.length !== 0;
  } catch (error) {
    sharedTextList.replaceChildren();
    sharedTextCount.textContent = "读取失败";
    sharedTextEmpty.hidden = true;
    showTextStatus(error.message || "暂时无法读取共享文字。", true);
  }
}

async function publishSharedText() {
  const text = sharedTextInput.value;
  if (!text.trim() || publishTextButton.disabled) return;
  publishTextButton.disabled = true;
  sharedTextInput.disabled = true;
  try {
    const response = await fetch("/api/texts", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ text }),
    });
    const result = await response.json();
    if (!response.ok) throw new Error(result.error || "发布失败。");
    sharedTextInput.value = "";
    textCharCount.textContent = "0 / 15000 字";
    showTextStatus("已发布，局域网内的其他人可以复制这段文字。");
    await loadSharedTexts();
  } catch (error) {
    showTextStatus(error.message || "发布失败，请重试。", true);
  } finally {
    sharedTextInput.disabled = false;
    publishTextButton.disabled = !sharedTextInput.value.trim();
  }
}

sharedTextInput.addEventListener("input", () => {
  textCharCount.textContent = sharedTextInput.value.length + " / 15000 字";
  publishTextButton.disabled = !sharedTextInput.value.trim();
  textStatus.hidden = true;
});
publishTextButton.addEventListener("click", publishSharedText);

searchInput.addEventListener("input", renderFiles);
refreshButton.addEventListener("click", loadFiles);
receiveInput.addEventListener("change", () => setIncomingFiles(receiveInput.files));
receiveButton.addEventListener("click", sendFilesToHost);
receiveDropZone.addEventListener("dragover", (event) => {
  event.preventDefault();
  receiveDropZone.classList.add("is-dragging");
});
receiveDropZone.addEventListener("dragleave", () => receiveDropZone.classList.remove("is-dragging"));
receiveDropZone.addEventListener("drop", (event) => {
  event.preventDefault();
  receiveDropZone.classList.remove("is-dragging");
  setIncomingFiles(event.dataTransfer.files);
});
document.addEventListener("keydown", (event) => {
  if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
    event.preventDefault();
    searchInput.focus();
  }
});

const isPrivateSite = document.body.dataset.privateSite === "true";
if (isPrivateSite) {
  manageLink.hidden = false;
  manageLink.textContent = "文件管理 ↗";
} else if (["localhost", "127.0.0.1", "::1"].includes(window.location.hostname)) {
  manageLink.hidden = false;
}

loadFiles();
loadSharedTexts();
window.setInterval(() => {
  if (!document.hidden) loadSharedTexts();
}, 5000);
