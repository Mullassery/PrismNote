/**
 * Extended Language Support System
 * Supports: Python, SQL, C++, Rust, Go, CUDA C++, Mojo, R, Julia, Scala, JavaScript, Markdown
 * 
 * Each language includes:
 * - Monaco editor mode for syntax highlighting
 * - File extension
 * - Execution runtime information
 * - Language-specific features
 */

export type CellLanguage =
  | 'python'
  | 'sql'
  | 'cpp'
  | 'rust'
  | 'go'
  | 'cuda'
  | 'mojo'
  | 'r'
  | 'julia'
  | 'scala'
  | 'typescript'
  | 'zig'
  | 'javascript'
  | 'markdown'
  | 'raw'

export interface LanguageConfig {
  name: string
  ext: string
  monacoMode: string
  category: 'scripting' | 'compiled' | 'data' | 'gpu' | 'markup' | 'other'
  /** Programs that can run it, of which one must be installed */
  runtimes: string[]
  features: {
    syntax_highlighting: boolean
    execution: boolean
  }
  description?: string
}

export const LANGUAGES: Record<CellLanguage, LanguageConfig> = {
  python: {
    name: 'Python',
    ext: '.py',
    monacoMode: 'python',
    category: 'scripting',
    runtimes: [],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'General-purpose scripting language. Best for data science and ML.',
  },

  sql: {
    name: 'SQL',
    ext: '.sql',
    monacoMode: 'sql',
    category: 'data',
    runtimes: [],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'Query a saved database connection.',
  },

  cpp: {
    name: 'C++',
    ext: '.cpp',
    monacoMode: 'cpp',
    category: 'compiled',
    runtimes: ['c++', 'g++', 'clang++'],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'High-performance compiled language. For algorithms and systems programming.',
  },

  rust: {
    name: 'Rust',
    ext: '.rs',
    monacoMode: 'rust',
    category: 'compiled',
    runtimes: ['rustc'],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'Memory-safe compiled language. Ideal for performance-critical code.',
  },

  go: {
    name: 'Go',
    ext: '.go',
    monacoMode: 'go',
    category: 'compiled',
    runtimes: ['go'],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'Simple compiled language. Great for concurrent systems and microservices.',
  },

  cuda: {
    name: 'CUDA C++',
    ext: '.cu',
    monacoMode: 'cpp',
    category: 'gpu',
    runtimes: ['nvcc'],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'GPU-accelerated C++. For NVIDIA CUDA-enabled GPUs.',
  },

  mojo: {
    name: 'Mojo',
    ext: '.mojo',
    monacoMode: 'python',
    category: 'scripting',
    runtimes: ['mojo'],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'Emerging language combining Python simplicity with systems programming performance.',
  },

  r: {
    name: 'R',
    ext: '.r',
    monacoMode: 'r',
    category: 'scripting',
    runtimes: ['Rscript'],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'Statistical computing language. Essential for data analysis and visualization.',
  },

  julia: {
    name: 'Julia',
    ext: '.jl',
    monacoMode: 'julia',
    category: 'scripting',
    runtimes: ['julia'],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'High-performance language for numerical computing and data science.',
  },

  scala: {
    name: 'Scala',
    ext: '.scala',
    monacoMode: 'scala',
    category: 'compiled',
    runtimes: ['scala-cli', 'scala'],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'JVM language combining functional and OOP. Great for big data (Spark).',
  },

  typescript: {
    name: 'TypeScript',
    ext: '.ts',
    monacoMode: 'typescript',
    category: 'scripting',
    runtimes: ['deno', 'bun', 'tsx', 'node'],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'Typed JavaScript for large-scale applications and web development.',
  },

  zig: {
    name: 'Zig',
    ext: '.zig',
    monacoMode: 'zig',
    category: 'compiled',
    runtimes: ['zig'],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'Modern systems language with improved memory safety and error handling.',
  },

  javascript: {
    name: 'JavaScript',
    ext: '.js',
    monacoMode: 'javascript',
    category: 'scripting',
    runtimes: ['node', 'deno', 'bun'],
    features: {
      syntax_highlighting: true,
      execution: true,
    },
    description: 'Language for web and server-side scripting.',
  },

  markdown: {
    name: 'Markdown',
    ext: '.md',
    monacoMode: 'markdown',
    category: 'markup',
    runtimes: [],
    features: {
      syntax_highlighting: true,
      execution: false,
    },
    description: 'Lightweight markup for documentation and notes.',
  },

  raw: {
    name: 'Raw',
    ext: '.txt',
    monacoMode: 'plaintext',
    category: 'other',
    runtimes: [],
    features: {
      syntax_highlighting: false,
      execution: false,
    },
    description: 'Plain text without syntax highlighting.',
  },
} as const

/**
 * Get Monaco editor mode for syntax highlighting
 */
export function getMonacoMode(language: CellLanguage): string {
  return LANGUAGES[language]?.monacoMode || 'plaintext'
}

/**
 * Check if a string is a valid language
 */
export function isValidLanguage(lang: unknown): lang is CellLanguage {
  return typeof lang === 'string' && lang in LANGUAGES
}

/**
 * Get available runtimes for a language
 */
export function getRuntimes(language: CellLanguage): string[] {
  return LANGUAGES[language]?.runtimes || []
}

/**
 * Check if language supports execution
 */
export function supportsExecution(language: CellLanguage): boolean {
  return LANGUAGES[language]?.features.execution || false
}

/**
 * Get all languages by category
 */
export function getLanguagesByCategory(category: LanguageConfig['category']): CellLanguage[] {
  return Object.entries(LANGUAGES)
    .filter(([, config]) => config.category === category)
    .map(([key]) => key as CellLanguage)
}

/**
 * Get all executable languages
 */
export function getExecutableLanguages(): CellLanguage[] {
  return Object.entries(LANGUAGES)
    .filter(([, config]) => config.features.execution)
    .map(([key]) => key as CellLanguage)
}

/**
 * SQL dialect identifiers — deliberately broader than `schemaParser.ts`'s
 * `DbType` (which only covers backends we can introspect via
 * INFORMATION_SCHEMA/PRAGMA queries). This set matches the SQL language's
 * `runtimes` list above and is used purely for connection-picker display.
 */
export type SqlDialectId =
  | 'postgresql'
  | 'mysql'
  | 'sqlite'
  | 'duckdb'
  | 'snowflake'
  | 'bigquery'
  | 'redshift'
  | 'tsql'
  | 'oracle'

export interface SqlDialectConfig {
  id: SqlDialectId
  name: string
  aliases: string[]
}

export const SQL_DIALECTS: Record<SqlDialectId, SqlDialectConfig> = {
  postgresql: { id: 'postgresql', name: 'PostgreSQL', aliases: ['postgresql', 'postgres', 'pg'] },
  mysql: { id: 'mysql', name: 'MySQL', aliases: ['mysql', 'mariadb'] },
  sqlite: { id: 'sqlite', name: 'SQLite', aliases: ['sqlite', 'sqlite3'] },
  duckdb: { id: 'duckdb', name: 'DuckDB', aliases: ['duckdb'] },
  snowflake: { id: 'snowflake', name: 'Snowflake', aliases: ['snowflake'] },
  bigquery: { id: 'bigquery', name: 'BigQuery', aliases: ['bigquery', 'bq'] },
  redshift: { id: 'redshift', name: 'Redshift', aliases: ['redshift'] },
  tsql: { id: 'tsql', name: 'T-SQL', aliases: ['tsql', 'mssql', 'sqlserver', 'sql-server', 't-sql'] },
  oracle: { id: 'oracle', name: 'Oracle', aliases: ['oracle', 'oracledb'] },
}

/**
 * Detect the canonical SQL dialect id from a free-form database type string
 * (e.g. a connection's `db_type` field, which may be 'postgres', 'pg', etc.)
 * Falls back to PostgreSQL — the most common default — when unrecognized.
 */
export function detectSqlDialect(dbType: string | null | undefined): SqlDialectId {
  const normalized = (dbType || '').toLowerCase().trim()
  for (const dialect of Object.values(SQL_DIALECTS)) {
    if (dialect.aliases.includes(normalized)) return dialect.id
  }
  return 'postgresql'
}

/**
 * Get the display config (name, aliases) for a SQL dialect id.
 */
export function getSqlDialect(dialect: SqlDialectId): SqlDialectConfig {
  return SQL_DIALECTS[dialect]
}

/**
 * Sort languages by category for UI display
 */
export function getLanguagesSorted(): { category: string; languages: Array<[CellLanguage, LanguageConfig]> }[] {
  const categories = ['scripting', 'data', 'compiled', 'gpu', 'markup', 'other'] as const
  
  return categories.map(category => ({
    category: category.charAt(0).toUpperCase() + category.slice(1),
    languages: Object.entries(LANGUAGES)
      .filter(([, config]) => config.category === category)
      .map(([key, config]) => [key as CellLanguage, config]),
  }))
}
