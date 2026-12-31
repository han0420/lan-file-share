const listElement = document.querySelector("#file-list");
const countElement = document.querySelector("#file-count");
const emptyElement = document.querySelector("#empty-state");
const errorElement = document.querySelector("#error-state");
const fileInput = document.querySelector("#file-input");
const dropZone = document.querySelector("#drop-zone");
const selectionLabel = document.querySelector("#selection-label");
const uploadButton = document.querySelector("#upload-button");
const uploadStatus = document.querySelector("#upload-status");
const addressesElement = document.querySelector("#network-addresses");
const inboxListElement = document.querySelector("#inbox-list");
const inboxCountElement = document.querySelector("#inbox-count");
const inboxEmptyElement = document.querySelector("#inbox-empty");
const inboxErrorElement = document.querySelector("#inbox-error");
const textAdminListElement = document.querySelector("#text-admin-list");
const textAdminCountElement = document.querySelector("#text-admin-count");
const textAdminEmptyElement = document.querySelector("#text-admin-empty");
const textAdminErrorElement = document.querySelector("#text-admin-error");
const clearTextsButton = document.querySelector("#clear-texts");
const clearFilesButton = document.querySelector("#clear-files");
const clearInboxButton = document.querySelector("#clear-inbox");
const storageSummaryElement = document.querySelector("#storage-summary");
const networkKickerElement = document.querySelector("#network-kicker");
const networkTitleElement = document.querySelector("#network-title");
const networkDescriptionElement = document.querySelector("#network-description");
const inboxAgeSelect = document.querySelector("#inbox-age");
const cleanupInboxButton = document.querySelector("#cleanup-inbox");
let selectedFiles = [];
let sharedTextTotal = 0;
let sharedFileTotal = 0;
let inboxFileTotal = 0;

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

function createAddressRow(item, port) {
  const row = document.createElement("div");
  row.className = "address-row";
  const address = "http://" + item.address + ":" + port + "/";

  const label = document.createElement("span");
  label.className = "address-interface";
  label.textContent = item.interfaceName;
  const link = document.createElement("a");
  link.href = address;
  link.target = "_blank";
  link.rel = "noreferrer";
  link.textContent = address;
  const copy = document.createElement("button");
  copy.type = "button";
  copy.className = "copy-button";
  copy.textContent = "复制";
  copy.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(address);
      copy.textContent = "已复制";
    } catch {
      window.prompt("复制下载地址", address);
    }
    window.setTimeout(() => {
      copy.textContent = "复制";
    }, 1500);
  });

  row.append(label, link, copy);
  return row;
}

async function loadAddresses() {
  const isPrivateSite = document.body.dataset.privateSite === "true";
  if (isPrivateSite) {
    networkKickerElement.textContent = "站点访问地址";
    networkTitleElement.textContent = "文件下载地址";
    networkDescriptionElement.textContent = "已登录用户可通过此站点地址访问共享文件。";
  }
  try {
    const response = await fetch("/api/info", { cache: "no-store" });
    if (!response.ok) throw new Error("无法读取本机网络地址。");
    const info = await response.json();
    addressesElement.replaceChildren();
    if (isPrivateSite) {
      renderSiteOrigin();
    } else if (!info.addresses.length) {
      addressesElement.textContent = "暂未发现局域网 IPv4 地址。";
    } else {
      for (const item of info.addresses) {
        addressesElement.append(createAddressRow(item, info.port));
      }
    }
    if (info.storage) {
      const { shared, inbox, limits } = info.storage;
      const usage = (name, area, maxFiles, maxBytes) => {
        const row = document.createElement("span");
        row.textContent = name + "  " + area.files + " / " + maxFiles + " 个 · " +
          formatSize(area.bytes) + " / " + formatSize(maxBytes);
        return row;
      };
      storageSummaryElement.replaceChildren(
        usage("共享区", shared, limits.sharedMaxFiles, limits.sharedMaxBytes),
        usage("收件箱", inbox, limits.inboxMaxFiles, limits.inboxMaxBytes)
      );
    }
  } catch (error) {
    if (isPrivateSite) renderSiteOrigin();
    else addressesElement.textContent = error.message;
    storageSummaryElement.textContent = "存储用量读取失败";
  }
}

function renderSiteOrigin() {
  const link = document.createElement("a");
  link.className = "site-address";
  link.href = location.origin;
  link.textContent = location.origin;
  addressesElement.replaceChildren(link);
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

  const remove = document.createElement("button");
  remove.className = "remove-button";
  remove.type = "button";
  remove.textContent = "移除";
  remove.addEventListener("click", () => removeFile(file.name, remove));

  row.append(icon, details, remove);
  return row;
}

function createInboxRow(file) {
  const row = document.createElement("article");
  row.className = "file-row";

  const icon = document.createElement("span");
  icon.className = "file-icon inbox-file-icon";
  icon.setAttribute("aria-hidden", "true");
  icon.textContent = "↓";

  const details = document.createElement("div");
  details.className = "file-details";
  const name = document.createElement("div");
  name.className = "file-name";
  name.textContent = file.name;
  const meta = document.createElement("div");
  meta.className = "file-meta";
  meta.textContent = formatSize(file.bytes) + " · 收到于 " + new Date(file.updatedAt).toLocaleString();
  details.append(name, meta);

  const download = document.createElement("a");
  download.className = "download-button";
  download.href = file.url;
  download.setAttribute("aria-label", "下载收到的文件 " + file.name);
  download.innerHTML = '<span>取回</span><span aria-hidden="true">↓</span>';

  const remove = document.createElement("button");
  remove.className = "remove-button";
  remove.type = "button";
  remove.textContent = "清理";
  remove.addEventListener("click", () => removeInboxFile(file.name, remove));

  row.append(icon, details, download, remove);
  return row;
}

function createTextAdminRow(entry) {
  const card = document.createElement("article");
  card.className = "text-entry";

  const header = document.createElement("div");
  header.className = "text-entry-header";
  const timestamp = document.createElement("span");
  timestamp.textContent = new Date(entry.createdAt).toLocaleString();
  const actions = document.createElement("div");
  actions.className = "text-entry-actions";

  const copy = document.createElement("button");
  copy.type = "button";
  copy.className = "copy-text-button";
  copy.textContent = "复制";
  copy.addEventListener("click", () => copySharedText(entry.text, copy));
  const remove = document.createElement("button");
  remove.type = "button";
  remove.className = "remove-button";
  remove.textContent = "删除";
  remove.addEventListener("click", () => removeSharedText(entry.id, remove));
  actions.append(copy, remove);
  header.append(timestamp, actions);

  const content = document.createElement("pre");
  content.className = "text-entry-content";
  content.textContent = entry.text;
  card.append(header, content);
  return card;
}

async function copySharedText(text, button) {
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

async function loadFiles() {
  try {
    const response = await fetch("/api/files", { cache: "no-store" });
    if (!response.ok) throw new Error("暂时无法读取文件清单。");
    const result = await response.json();
    listElement.replaceChildren(...result.files.map(createFileRow));
    sharedFileTotal = result.files.length;
    countElement.textContent = result.files.length + " 个文件";
    emptyElement.hidden = result.files.length !== 0;
    errorElement.hidden = true;
    clearFilesButton.disabled = result.files.length === 0;
  } catch (error) {
    listElement.replaceChildren();
    emptyElement.hidden = true;
    errorElement.textContent = error.message || "暂时无法读取文件清单。";
    errorElement.hidden = false;
    countElement.textContent = "读取失败";
    clearFilesButton.disabled = true;
  }
}

async function loadSharedTexts() {
  try {
    const response = await fetch("/api/texts", { cache: "no-store" });
    if (!response.ok) throw new Error("暂时无法读取共享文字。");
    const result = await response.json();
    textAdminListElement.replaceChildren(...result.texts.map(createTextAdminRow));
    sharedTextTotal = result.texts.length;
    textAdminCountElement.textContent = result.texts.length + " 条";
    textAdminEmptyElement.hidden = result.texts.length !== 0;
    textAdminErrorElement.hidden = true;
    clearTextsButton.disabled = result.texts.length === 0;
  } catch (error) {
    textAdminListElement.replaceChildren();
    textAdminEmptyElement.hidden = true;
    textAdminErrorElement.textContent = error.message || "暂时无法读取共享文字。";
    textAdminErrorElement.hidden = false;
    textAdminCountElement.textContent = "读取失败";
    clearTextsButton.disabled = true;
  }
}

async function loadInbox() {
  try {
    const response = await fetch("/api/inbox", { cache: "no-store" });
    if (!response.ok) throw new Error("暂时无法读取收件箱。");
    const result = await response.json();
    inboxListElement.replaceChildren(...result.files.map(createInboxRow));
    inboxFileTotal = result.files.length;
    inboxCountElement.textContent = result.files.length + " 个文件";
    inboxEmptyElement.hidden = result.files.length !== 0;
    inboxErrorElement.hidden = true;
    clearInboxButton.disabled = result.files.length === 0;
    cleanupInboxButton.disabled = result.files.length === 0;
  } catch (error) {
    inboxListElement.replaceChildren();
    inboxEmptyElement.hidden = true;
    inboxErrorElement.textContent = error.message || "暂时无法读取收件箱。";
    inboxErrorElement.hidden = false;
    inboxCountElement.textContent = "读取失败";
    clearInboxButton.disabled = true;
    cleanupInboxButton.disabled = true;
  }
}

function showUploadStatus(message, isError = false) {
  uploadStatus.textContent = message;
  uploadStatus.classList.toggle("notice-error", isError);
  uploadStatus.hidden = false;
}

function updateSelection(files) {
  selectedFiles = Array.from(files || []);
  uploadButton.disabled = selectedFiles.length === 0;
  selectionLabel.textContent = selectedFiles.length
    ? selectedFiles.length + " 个文件已选择"
    : "尚未选择文件";
  uploadStatus.hidden = true;
}

async function uploadSelectedFiles() {
  if (!selectedFiles.length || uploadButton.disabled) return;
  uploadButton.disabled = true;
  fileInput.disabled = true;
  let uploaded = 0;
  const failures = [];
  const renamed = [];

  for (let index = 0; index < selectedFiles.length; index += 1) {
    const file = selectedFiles[index];
    showUploadStatus("正在添加 " + (index + 1) + " / " + selectedFiles.length + "：" + file.name);
    try {
      const response = await fetch("/api/files?name=" + encodeURIComponent(file.name), {
        method: "PUT",
        headers: { "Content-Type": "application/octet-stream" },
        body: file,
      });
      const result = await response.json();
      if (!response.ok) throw new Error(result.error || "上传失败。");
      if (result.name && result.name !== file.name) renamed.push(result.name);
      uploaded += 1;
    } catch (error) {
      failures.push(file.name + "：" + (error.message || "上传失败"));
    }
  }

  fileInput.disabled = false;
  updateSelection([]);
  fileInput.value = "";
  const saved = renamed.length ? " 已另存为 " + renamed.join("、") + "。" : "";
  if (failures.length) {
    showUploadStatus(
      (uploaded ? "已添加 " + uploaded + " 个文件。 " : "") + failures.join("；") + saved,
      true,
    );
  } else {
    showUploadStatus("已添加 " + uploaded + " 个文件，可以把下载地址分享给局域网内的人。" + saved);
  }
  await Promise.all([loadFiles(), loadAddresses()]);
}

async function removeFile(name, button) {
  if (!window.confirm("从共享区移除“" + name + "”？")) return;
  button.disabled = true;
  try {
    const response = await fetch("/api/files?name=" + encodeURIComponent(name), {
      method: "DELETE",
    });
    const result = await response.json();
    if (!response.ok) throw new Error(result.error || "移除失败。");
    showUploadStatus("已移除 " + name);
    await Promise.all([loadFiles(), loadAddresses()]);
  } catch (error) {
    showUploadStatus(error.message || "移除失败。", true);
    button.disabled = false;
  }
}

async function removeInboxFile(name, button) {
  if (!window.confirm("从收件箱永久删除“" + name + "”？")) return;
  button.disabled = true;
  try {
    const response = await fetch("/api/inbox?name=" + encodeURIComponent(name), {
      method: "DELETE",
    });
    const result = await response.json();
    if (!response.ok) throw new Error(result.error || "清理失败。");
    await Promise.all([loadInbox(), loadAddresses()]);
  } catch (error) {
    showUploadStatus(error.message || "清理失败。", true);
    button.disabled = false;
  }
}

async function cleanupOldInbox() {
  const days = Number(inboxAgeSelect.value);
  if (!window.confirm("清理收件箱中修改时间早于 " + days + " 天的文件？删除后不可恢复。")) return;
  cleanupInboxButton.disabled = true;
  try {
    const response = await fetch("/api/inbox?olderThanDays=" + encodeURIComponent(days), {
      method: "DELETE",
    });
    const result = await response.json();
    if (!response.ok) throw new Error(result.error || "清理失败。");
    await Promise.all([loadInbox(), loadAddresses()]);
    if (!result.removed) {
      inboxErrorElement.textContent = "没有需要清理的旧文件。";
      inboxErrorElement.hidden = false;
    }
  } catch (error) {
    inboxErrorElement.textContent = error.message || "清理失败。";
    inboxErrorElement.hidden = false;
  } finally {
    cleanupInboxButton.disabled = inboxFileTotal === 0;
  }
}

async function removeSharedText(id, button) {
  if (!window.confirm("从局域网文字剪贴板删除这条内容？")) return;
  button.disabled = true;
  try {
    const response = await fetch("/api/texts?id=" + encodeURIComponent(id), {
      method: "DELETE",
    });
    const result = await response.json();
    if (!response.ok) throw new Error(result.error || "删除失败。");
    await loadSharedTexts();
  } catch (error) {
    showUploadStatus(error.message || "删除失败。", true);
    button.disabled = false;
  }
}

async function clearAll(button, message, requestUrl, reload, errorElement) {
  if (!window.confirm(message)) return;
  button.disabled = true;
  try {
    const response = await fetch(requestUrl, { method: "DELETE" });
    const result = await response.json();
    if (!response.ok) throw new Error(result.error || "清空失败，请重试。");
    await reload();
  } catch (error) {
    errorElement.textContent = error.message || "清空失败，请重试。";
    errorElement.hidden = false;
    button.disabled = false;
  }
}

clearTextsButton.addEventListener("click", () => {
  clearAll(
    clearTextsButton,
    "清空全部共享文字？当前 " + sharedTextTotal + " 条，删除后不可恢复。",
    "/api/texts?all=1",
    loadSharedTexts,
    textAdminErrorElement,
  );
});

clearFilesButton.addEventListener("click", () => {
  clearAll(
    clearFilesButton,
    "从共享区删除全部文件？当前 " + sharedFileTotal + " 个，删除后不可恢复。",
    "/api/files?all=1",
    loadFiles,
    errorElement,
  );
});

clearInboxButton.addEventListener("click", () => {
  clearAll(
    clearInboxButton,
    "清空收件箱全部文件？当前 " + inboxFileTotal + " 个，删除后不可恢复。",
    "/api/inbox?all=1",
    loadInbox,
    inboxErrorElement,
  );
});
cleanupInboxButton.addEventListener("click", cleanupOldInbox);

fileInput.addEventListener("change", () => updateSelection(fileInput.files));
uploadButton.addEventListener("click", uploadSelectedFiles);
dropZone.addEventListener("dragover", (event) => {
  event.preventDefault();
  dropZone.classList.add("is-dragging");
});
dropZone.addEventListener("dragleave", () => dropZone.classList.remove("is-dragging"));
dropZone.addEventListener("drop", (event) => {
  event.preventDefault();
  dropZone.classList.remove("is-dragging");
  updateSelection(event.dataTransfer.files);
});

loadAddresses();
loadFiles();
loadInbox();
loadSharedTexts();
