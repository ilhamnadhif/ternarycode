"""Local Python cells. Each notebook gets its own process, started on demand."""
import ast
import base64
import contextlib
import io
import json
import linecache
import os
import sys
import traceback

# Keep protocol streams separate from prints, native libraries and subprocesses.
requests = os.fdopen(os.dup(0), 'r', encoding='utf-8')
responses = os.fdopen(os.dup(1), 'w', encoding='utf-8')
with open(os.devnull, 'r+') as null:
    for fd in (0, 1, 2):
        os.dup2(null.fileno(), fd)
sys.path.insert(0, os.getcwd())
scope = {'__name__': '__main__'}
limit = 65536


class Stream(io.TextIOBase):
    def __init__(self, name):
        self.name = name

    def write(self, text):
        global remaining
        if text and remaining:
            if not outputs or outputs[-1].get('name') != self.name:
                outputs.append(dict(output_type='stream', name=self.name, text=''))
            outputs[-1]['text'] += text[:remaining]
            remaining = max(0, remaining - len(text))
            if not remaining:
                outputs[-1]['text'] += '\n…'
        return len(text)


def display(value):
    global remaining
    if not remaining:
        return
    text = repr(value)[:remaining]
    remaining -= len(text) + 1 if len(text) < remaining else remaining
    data = {'text/plain': text}
    if hasattr(value, '_repr_png_'):
        png = value._repr_png_()
        if isinstance(png, bytes) and len(png) <= 1024 * 1024:
            data['image/png'] = base64.b64encode(png).decode('ascii')
    outputs.append(dict(output_type='display_data', data=data, metadata={}))


scope['display'] = display
for number, request in enumerate(requests, start=1):
    source = json.loads(request)
    name = '<Cell [{}]>'.format(number)
    outputs = []
    remaining = limit
    linecache.cache[name] = (len(source), None, source.splitlines(True), name)
    with contextlib.redirect_stdout(Stream('stdout')), contextlib.redirect_stderr(Stream('stderr')):
        try:
            tree = ast.parse(source, name)
            last = tree.body.pop() if tree.body and isinstance(tree.body[-1], ast.Expr) else None
            exec(compile(tree, name, 'exec'), scope)
            if last:
                value = eval(compile(ast.Expression(last.value), name, 'eval'), scope)
                if value is not None and not source.rstrip().endswith(';'):
                    scope['_'] = value
                    display(value)
                    if outputs and outputs[-1]['output_type'] == 'display_data':
                        outputs[-1].update(output_type='execute_result', execution_count=number)
            plt = sys.modules.get('matplotlib.pyplot')
            if plt:
                for fig in plt.get_fignums()[:8]:
                    image = io.BytesIO()
                    plt.figure(fig).savefig(image, format='png', bbox_inches='tight')
                    if image.tell() <= 1024 * 1024:
                        data = {'image/png': base64.b64encode(image.getvalue()).decode('ascii')}
                        outputs.append(dict(output_type='display_data', data=data, metadata={}))
                plt.close('all')
        except BaseException as exc:
            trace = traceback.format_exception(type(exc), exc, exc.__traceback__.tb_next, limit=20)
            outputs.append(dict(output_type='error', ename=type(exc).__name__, evalue=str(exc)[:4096],
                                traceback=''.join(trace)[-limit:].splitlines()))
    linecache.cache.pop(name, None)
    responses.write(json.dumps(dict(execution_count=number, outputs=outputs)) + '\n')
    responses.flush()
