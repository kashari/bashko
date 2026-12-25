export interface RevisionComparison {
  repository: string;
  left: string;
  right: string;
  leftLabel?: string | null;
  rightLabel?: string | null;
}

type RevisionComparisonService = (comparison: RevisionComparison) => void;
let comparisonService: RevisionComparisonService | undefined;

export function provideRevisionComparisonService(open: RevisionComparisonService): () => void {
  comparisonService = open;
  return () => {
    if (comparisonService === open) comparisonService = undefined;
  };
}
