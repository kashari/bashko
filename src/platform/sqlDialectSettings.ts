import type { SqlDialectRule, SqlDialectRuleKind, SqlFileDialect } from "./ipc";

const SQL_FILE_DIALECTS: readonly SqlFileDialect[] = ["generic", "oracle", "postgres"];
const SQL_DIALECT_RULE_KINDS: readonly SqlDialectRuleKind[] = ["file", "directory", "pattern"];

interface SqlDialectSettings {
  globalSqlDialect: SqlFileDialect | null;
  projectSqlDialect: SqlFileDialect | null;
  sqlDialectRules: SqlDialectRule[];
}

function validateSqlFileDialect(value: unknown): SqlFileDialect | null {
  return SQL_FILE_DIALECTS.find((dialect) => dialect === value) ?? null;
}

export function validateSqlDialectSettings(raw: unknown): SqlDialectSettings {
  const settings = raw as Partial<Record<keyof SqlDialectSettings, unknown>> | null | undefined;
  return {
    globalSqlDialect: validateSqlFileDialect(settings?.globalSqlDialect),
    projectSqlDialect: validateSqlFileDialect(settings?.projectSqlDialect),
    sqlDialectRules: Array.isArray(settings?.sqlDialectRules)
      ? settings.sqlDialectRules.flatMap((raw) => {
          const kind = SQL_DIALECT_RULE_KINDS.find((key) => key === raw?.kind);
          return kind && typeof raw.match === "string"
            ? [{ kind, match: raw.match, dialect: validateSqlFileDialect(raw.dialect) }]
            : [];
        })
      : [],
  };
}
