export type ResponseGate = () => boolean;

export const createResponseOrder = (): (() => ResponseGate) => {
  let issued = 0;
  let applied = 0;
  return () => {
    const seq = ++issued;
    return () => {
      if (seq < applied) return false;
      applied = seq;
      return true;
    };
  };
};
