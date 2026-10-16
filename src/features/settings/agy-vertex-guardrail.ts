/** 【Vertex 防护】Antigravity 设置详情使用的本机接入事实。
 *  只放项目、模型和调用地址，不放 API 密钥。密钥留在本机文件里。 */

export const AGY_VERTEX_GUARDRAIL = {
  projectId: "project-1141a96f-5ab2-42b3-a5d",
  projectName: "My First Project",
  billingAccountId: "01E559-FC92E9-D4E9E7",
  location: "global",
  model: "gemini-4-argon",
  monthlyCapUsd: 30,
  requestsPerMinute: 10,
  /** 相对用户主目录，避免把某台机器的绝对路径写进界面。 */
  keyFileHint: ".gemini/vertex-gemini-4-argon.txt",
} as const;

export function agyVertexEndpoint(): string {
  const guardrail = AGY_VERTEX_GUARDRAIL;
  return `https://aiplatform.googleapis.com/v1/projects/${guardrail.projectId}/locations/${guardrail.location}/publishers/google/models/${guardrail.model}:generateContent`;
}

export function agyVertexStreamEndpoint(): string {
  const guardrail = AGY_VERTEX_GUARDRAIL;
  return `https://aiplatform.googleapis.com/v1/projects/${guardrail.projectId}/locations/${guardrail.location}/publishers/google/models/${guardrail.model}:streamGenerateContent?alt=sse`;
}

export function agyVertexSampleCommand(): string {
  const endpoint = agyVertexEndpoint();
  const keyPath = AGY_VERTEX_GUARDRAIL.keyFileHint;
  return [
    `curl -X POST "${endpoint}" \\`,
    `  -H "Content-Type: application/json" \\`,
    `  -H "x-goog-api-key: $(cat ~/${keyPath})" \\`,
    `  -d '{"contents":[{"role":"user","parts":[{"text":"Hello"}]}]}'`,
  ].join("\n");
}

export const AGY_VERTEX_LINKS = {
  credits: `https://console.cloud.google.com/billing/${AGY_VERTEX_GUARDRAIL.billingAccountId}/credits/all?authuser=0&organizationId=0`,
  billingOverview: `https://console.cloud.google.com/billing/${AGY_VERTEX_GUARDRAIL.billingAccountId}/overview?authuser=0&organizationId=0`,
  apiCredentials: `https://console.cloud.google.com/apis/credentials?project=${AGY_VERTEX_GUARDRAIL.projectId}`,
  vertexStudio: `https://console.cloud.google.com/vertex-ai/studio?project=${AGY_VERTEX_GUARDRAIL.projectId}`,
  budgets: `https://console.cloud.google.com/billing/budgets?project=${AGY_VERTEX_GUARDRAIL.projectId}`,
  quotas: `https://console.cloud.google.com/iam-admin/quotas?project=${AGY_VERTEX_GUARDRAIL.projectId}`,
  orgPolicies: `https://console.cloud.google.com/iam-admin/orgpolicies/list?project=${AGY_VERTEX_GUARDRAIL.projectId}`,
} as const;
