//! Names that a program has without an import. A file of the project can have one of its own with the same name.

/// Also what browsers, Node and the usual test programs add.
pub const IN_SCRIPTS: &str = "\
    AbortController AbortSignal Array ArrayBuffer BigInt Blob Boolean Buffer Comment CustomEvent \
    DOMException Date Document DocumentFragment Element Error Event EventSource EventTarget File \
    FileReader FormData Function HTMLElement Headers Image Infinity IntersectionObserver Intl JSON \
    KeyboardEvent Map Math MessageChannel MouseEvent MutationObserver NaN Node Notification Number \
    Object Option Promise Proxy Range RangeError Reflect RegExp Request ResizeObserver Response \
    Selection Set String Symbol SyntaxError Text TextDecoder TextEncoder TypeError URL \
    URLSearchParams Uint8Array WeakMap WeakRef WeakSet WebSocket Worker XMLHttpRequest after \
    afterAll afterEach alert atob before beforeAll beforeEach btoa cancelAnimationFrame \
    clearInterval clearTimeout close confirm console crypto customElements decodeURIComponent \
    describe document encodeURIComponent event expect exports fetch getComputedStyle global \
    globalThis history isNaN it jest localStorage location matchMedia module name navigator open \
    parseFloat parseInt performance process prompt queueMicrotask requestAnimationFrame require \
    screen sessionStorage setImmediate setInterval setTimeout status structuredClone test undefined \
    vi window";

pub const IN_PYTHON: &str = "\
    ArithmeticError AssertionError AttributeError BaseException BaseExceptionGroup BlockingIOError \
    BrokenPipeError BufferError BytesWarning ChildProcessError ConnectionAbortedError \
    ConnectionError ConnectionRefusedError ConnectionResetError DeprecationWarning EOFError Ellipsis \
    EncodingWarning EnvironmentError Exception ExceptionGroup False FileExistsError \
    FileNotFoundError FloatingPointError FutureWarning GeneratorExit IOError ImportError \
    ImportWarning IndentationError IndexError InterruptedError IsADirectoryError KeyError \
    KeyboardInterrupt LookupError MemoryError ModuleNotFoundError NameError None NotADirectoryError \
    NotImplemented NotImplementedError OSError OverflowError PendingDeprecationWarning \
    PermissionError ProcessLookupError PythonFinalizationError RecursionError ReferenceError \
    ResourceWarning RuntimeError RuntimeWarning StopAsyncIteration StopIteration SyntaxError \
    SyntaxWarning SystemError SystemExit TabError TimeoutError True TypeError UnboundLocalError \
    UnicodeDecodeError UnicodeEncodeError UnicodeError UnicodeTranslateError UnicodeWarning \
    UserWarning ValueError Warning ZeroDivisionError abs aiter all anext any ascii bin bool \
    breakpoint bytearray bytes callable chr classmethod compile complex copyright credits delattr \
    dict dir divmod enumerate eval exec exit filter float format frozenset getattr globals hasattr \
    hash help hex id input int isinstance issubclass iter len license list locals map max memoryview \
    min next object oct open ord pow print property quit range repr reversed round set setattr slice \
    sorted staticmethod str sum super tuple type vars zip";
