// 面板前端 API 门面（thin 入口，保持既有 `from './client'` 导入路径不变）：
//   ./client/types.ts — 数据模型、标签映射、纯工具
//   ./client/http.ts  — fetch 封装、网关重定向、原始上传、任务轮询
//   ./client/api.ts   — 按域分组组合出的端点集合 `api`
export * from './client/types';
export { api } from './client/api';
export { VIEWER_TAG } from './client/types';
