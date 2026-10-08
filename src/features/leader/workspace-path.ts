/** Only Windows absolute paths treat backslashes as directory separators. */
export function isWindowsWorkspacePath(path: string): boolean {
  return /^[A-Za-z]:[\\/]/.test(path);
}

export function leaderWorkspacePathKey(path: string): string {
  if (!isWindowsWorkspacePath(path)) return path;
  // Never resolve case, trailing separators, dot segments or links.
  return path.replace(/\\/g, "/");
}

export function sameLeaderWorkspace(a: string, b: string): boolean {
  return leaderWorkspacePathKey(a) === leaderWorkspacePathKey(b);
}
