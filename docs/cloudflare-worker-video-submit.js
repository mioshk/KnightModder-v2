/**
 * KnightModder 精彩视频投稿中转（Cloudflare Worker）
 *
 * 作用：软件内投稿时 POST JSON `{ "title": "...", "body": "..." }` 到这里，
 * Worker 在服务端用 GITHUB_TOKEN 调 GitHub API 在仓库里创建 Issue。
 * 令牌只保存在 Cloudflare 的环境变量（Secret）里，不会写进公开仓库。
 *
 * 部署步骤（Cloudflare 控制台）：
 *   1. Workers & Pages → Create → Create Worker，起个名字（如 knightmodder-submit），部署默认代码。
 *   2. Edit code → 把本文件内容整段粘贴进去 → Deploy。
 *   3. Settings → Variables and Secrets：
 *        - GITHUB_TOKEN  （类型选 Secret，必填）fine-grained token：
 *            仅选仓库 mioshk/KnightModder-v2，Repository permissions 只开 Issues: Read and write。
 *        - ISSUE_REPO    （Text，选填）默认 mioshk/KnightModder-v2
 *        - ISSUE_LABELS  （Text，选填）逗号分隔，默认 video-submission
 *   4. 复制 Worker 地址（https://knightmodder-submit.<你的子域>.workers.dev）
 *      填到 KnightModder 管理工具「精彩视频」标签页的「投稿服务地址」，保存并推送；
 *      或直接写进 videos.json 的 issue_endpoint 字段。
 *
 * 测试：浏览器直接打开 Worker 地址应返回
 *   {"ok":true,"service":"knightmodder-video-submit",...}
 */

const DEFAULT_REPO = "mioshk/KnightModder-v2";
const DEFAULT_LABELS = "video-submission";
const TITLE_PREFIXES = ["[精彩视频投稿]", "[精彩视频投稿·新分类]", "[分类申请]"];

function json(data) {
  return new Response(JSON.stringify(data), {
    status: 200,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
    },
  });
}

export default {
  async fetch(request, env) {
    if (request.method === "GET") {
      return json({
        ok: true,
        service: "knightmodder-video-submit",
        hint: "POST JSON {title, body}",
      });
    }
    if (request.method !== "POST") {
      return json({ ok: false, error: "只支持 POST 投稿请求" });
    }

    const token = String(env.GITHUB_TOKEN || "").trim();
    if (!token) {
      return json({ ok: false, error: "Worker 未配置 GITHUB_TOKEN" });
    }

    const raw = await request.text();
    if (raw.length > 20000) {
      return json({ ok: false, error: "投稿内容过长" });
    }
    let data;
    try {
      data = JSON.parse(raw);
    } catch (e) {
      return json({ ok: false, error: "请求不是有效的 JSON" });
    }

    const title = String((data && data.title) || "").trim();
    let body = String((data && data.body) || "").trim();
    if (!title || title.length > 200) {
      return json({ ok: false, error: "投稿标题为空或过长" });
    }
    if (!TITLE_PREFIXES.some((prefix) => title.startsWith(prefix))) {
      return json({ ok: false, error: "投稿标题格式不正确" });
    }
    if (!body) {
      return json({ ok: false, error: "投稿内容为空" });
    }
    if (body.length > 8000) {
      body = body.slice(0, 8000);
    }

    const repo = String(env.ISSUE_REPO || DEFAULT_REPO).trim() || DEFAULT_REPO;
    const labels = String(env.ISSUE_LABELS || DEFAULT_LABELS)
      .split(/[,，;；]/)
      .map((s) => s.trim())
      .filter(Boolean);

    let ghResp;
    try {
      ghResp = await fetch(`https://api.github.com/repos/${repo}/issues`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${token}`,
          Accept: "application/vnd.github+json",
          "X-GitHub-Api-Version": "2022-11-28",
          "User-Agent": "KnightModder-Video-Submit-Worker",
          "Content-Type": "application/json",
        },
        body: JSON.stringify({ title, body, labels }),
      });
    } catch (e) {
      return json({ ok: false, error: "Worker 连接 GitHub 失败：" + String(e) });
    }

    const text = await ghResp.text();
    let payload = null;
    try {
      payload = JSON.parse(text);
    } catch (e) {
      payload = null;
    }

    if (!ghResp.ok) {
      const status = ghResp.status;
      let message = (payload && payload.message) || text.slice(0, 200) || "GitHub 请求失败";
      if (status === 401) {
        message = "Worker 的 GITHUB_TOKEN 无效或已过期";
      } else if (status === 403) {
        message = "Worker 的 GITHUB_TOKEN 权限不足或触发 GitHub 频率限制";
      } else if (status === 404) {
        message = "找不到 ISSUE_REPO 或 GITHUB_TOKEN 没有该仓库权限";
      }
      return json({ ok: false, error: message });
    }

    return json({
      ok: true,
      number: (payload && payload.number) || 0,
      url: (payload && payload.html_url) || "",
    });
  },
};
