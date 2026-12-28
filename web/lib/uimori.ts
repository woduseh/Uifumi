import type { UimoriLinkState } from './types';

export function liveLinkBlockReason(status: UimoriLinkState['persona_sync']) {
  if (status === 'native') {
    return '네이티브 페르소나로 등록되어 Live Link를 사용할 수 없습니다. Uimori에서 편집하세요. 일부 카드 정보가 유지되지 않고 .charx로 다시 내보낼 수 없으니 원본 공방을 보관하세요.';
  }
  if (status === 'unknown') {
    return '등록된 페르소나의 저장 형식을 확인하지 못해 Live Link를 중지했습니다. 수동으로 반영하면 같은 ID의 형식을 다시 확인하고 Risu 카드일 때만 갱신합니다.';
  }
  return null;
}
