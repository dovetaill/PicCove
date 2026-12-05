import { RefObject, useEffect, useState } from 'react';

interface UseScrollPositionProps {
  targetRef?: RefObject<HTMLElement | Document | undefined>;
  threshold?: number;
}

export function useHasScrolled({
  targetRef,
  threshold = 4,
}: UseScrollPositionProps = {}): boolean {
  const [scrolled, setScrolled] = useState(false);

  useEffect(() => {
    const target = targetRef?.current || document;
    const scrollable = target === document ? window : target;

    const update = () => {
      const scrollY =
        target === document
          ? window.scrollY
          : (target as HTMLElement).scrollTop;
      const next = scrollY > threshold;
      setScrolled((prev) => (prev === next ? prev : next));
    };

    scrollable.addEventListener('scroll', update, { passive: true });
    update();

    return () => {
      scrollable.removeEventListener('scroll', update);
    };
  }, [targetRef, threshold]);

  return scrolled;
}

