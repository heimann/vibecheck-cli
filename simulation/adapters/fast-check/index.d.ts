import type { Arbitrary } from 'fast-check';

export declare const RUNNER: 'vibecheck-sim-fast-check';
export declare function propertySeed(base: string | number, name: string): number;
export declare function chainStart(): string;
export declare function regressionId(property: string, replay: unknown): string;
/** Counts the case being run under `name`, for `--cover` rules. */
export declare function label(name: string): void;
/**
 * Checks `predicate` on values from `arbitrary` and appends the report lines
 * `vibecheck-sim run` judges. Rejects with the shrunk input on failure.
 */
export declare function check<T>(
  name: string,
  arbitrary: Arbitrary<T>,
  predicate: (value: T) => boolean | void | Promise<boolean | void>,
): Promise<void>;
