import type { UimoriPushResult } from '../lib/types';

interface UimoriPushNoticeProps {
  result: UimoriPushResult;
  onDismiss: () => void;
}

export function UimoriPushNotice({ result, onDismiss }: UimoriPushNoticeProps) {
  const findings = result.unsupported_findings;
  return (
    <div className="notice-bar uimori-push-notice">
      <div>
        <output>
          <strong>Uimori 등록 완료 · {result.title}</strong> ({result.target_id})
          {result.persona_sync === 'risu' && ' · Risu 페르소나 동기화 가능'}
          {result.warnings?.map((warning, index) => (
            <span key={index}>{warning}</span>
          ))}
        </output>
        {findings && findings.length > 0 && (
          <details>
            <summary>미지원 항목 자세히 보기 ({findings.length}건)</summary>
            <ul>
              {findings.map((item, index) => (
                <li key={index}>
                  {item.message} <code>{item.code}</code>
                </li>
              ))}
            </ul>
          </details>
        )}
      </div>
      <button type="button" className="btn-ghost btn-compact" onClick={onDismiss}>
        닫기
      </button>
    </div>
  );
}
