import { CSSProperties } from 'react';
import deepseekHarnessIcon from '../../assets/icons/deepseek-harness.png';

type DeepSeekHarnessIconProps = {
  className?: string;
  style?: CSSProperties;
};

export function DeepSeekHarnessIcon({
  className = 'nav-item-icon',
  style,
}: DeepSeekHarnessIconProps) {
  return (
    <img
      className={className}
      style={{ borderRadius: 4, ...style }}
      src={deepseekHarnessIcon}
      alt=""
      aria-hidden="true"
      draggable={false}
    />
  );
}
