export function maskUserPath(rawPath: string, homeDir?: string): string {
  if (!rawPath) return '';
  if (homeDir) {
    const normHome = homeDir.replace(/[\\/]+$/, '');
    if (normHome && rawPath.toLowerCase().startsWith(normHome.toLowerCase())) {
      return `~${rawPath.slice(normHome.length)}`;
    }
  }
  return rawPath
    .replace(/^[A-Za-z]:\\Users\\[^\\]+/i, '~')
    .replace(/^\/(?:Users|home)\/[^/]+/i, '~');
}

export function estimateTokensClient(text: string): number {
  if (!text) return 0;
  return Math.ceil(text.length / 3.2);
}
